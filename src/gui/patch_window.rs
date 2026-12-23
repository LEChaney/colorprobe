//! The patch window process: one window, filled with one exact color.
//!
//! Run as `colorprobe patch-window` by the app (see [`super::patch`]). It
//! reads [`Command`]s from stdin and writes [`Report`]s to stdout.
//!
//! Why a separate process with its own renderer? To show a color beyond sRGB
//! under Windows color management (ACM or HDR), an app must present a 16-bit
//! floating point swapchain tagged as scRGB. The GUI toolkit only offers an
//! 8-bit untagged swapchain, so this window drives wgpu directly. It draws
//! nothing but a clear: no shaders, no blending, no dithering, so the pixel
//! value is exactly what was asked for.
//!
//! Controls: double-click toggles fullscreen; Escape leaves fullscreen, or
//! closes the window.

use std::io::{BufRead, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Fullscreen, Window, WindowId, WindowLevel};

use super::patch_protocol::{Command, Report, SwapColor};

/// Two clicks closer together than this are a double-click.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

/// How long to wait before drawing again when the screen wasn't ready.
const RETRY: Duration = Duration::from_millis(20);

/// Entry point for `colorprobe patch-window`.
pub fn run() -> Result<()> {
    // While a patch is up, the screen must not go to sleep mid-measurement.
    crate::platform::keep_display_awake();
    let event_loop = EventLoop::<Command>::with_user_event().build()?;
    let proxy = event_loop.create_proxy();
    // Commands arrive on stdin; when the app goes away stdin closes and we quit.
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if let Some(cmd) = Command::parse(&line)
                && proxy.send_event(cmd).is_err()
            {
                return;
            }
        }
        let _ = proxy.send_event(Command::Quit);
    });
    let mut app = PatchApp::default();
    event_loop.run_app(&mut app)?;
    Ok(())
}

fn report(r: &Report) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{}", r.to_line());
    let _ = out.flush();
}

#[derive(Default)]
struct PatchApp {
    window: Option<Arc<Window>>,
    gpu: Option<Gpu>,
    color: Option<SwapColor>,
    /// The color last handed to the screen.
    shown: Option<SwapColor>,
    title: String,
    /// A run is measuring the patch (shared with the watching thread).
    guarded: Arc<AtomicBool>,
    monitor: Option<String>,
    last_click: Option<Instant>,
}

impl PatchApp {
    fn set_fullscreen(&mut self, on: bool) {
        if let Some(w) = &self.window {
            w.set_fullscreen(on.then_some(Fullscreen::Borderless(None)));
            report(&Report::Fullscreen(on));
        }
    }

    fn is_fullscreen(&self) -> bool {
        self.window.as_ref().is_some_and(|w| w.fullscreen().is_some())
    }

    /// Tell the app when the window moves to another monitor.
    fn check_monitor(&mut self) {
        let name = self.window.as_ref().and_then(|w| w.current_monitor()).and_then(|m| m.name());
        if name.is_some() && name != self.monitor {
            self.monitor = name.clone();
            report(&Report::Monitor(name.unwrap_or_default()));
        }
    }

    fn redraw(&self) {
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }
}

/// Environment variable naming the display to open the patch window on.
pub const DISPLAY_ENV: &str = "COLORPROBE_PATCH_DISPLAY";

impl ApplicationHandler<Command> for PatchApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let mut attrs = Window::default_attributes()
            .with_title("colorprobe patch")
            .with_inner_size(LogicalSize::new(420.0, 420.0))
            // Stay above every other window, so a click elsewhere during a
            // run can't hide the patch from the instrument.
            .with_window_level(WindowLevel::AlwaysOnTop);
        // The command line can ask for a display (GDI name, e.g. \\.\DISPLAY1).
        if let Ok(wanted) = std::env::var(DISPLAY_ENV)
            && let Some(m) = event_loop.available_monitors().find(|m| m.name().is_some_and(|n| n.eq_ignore_ascii_case(&wanted)))
        {
            let p = m.position();
            attrs = attrs.with_position(winit::dpi::PhysicalPosition::new(p.x + 40, p.y + 40));
        }
        let window = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                report(&Report::Error(format!("could not open the patch window: {e}")));
                event_loop.exit();
                return;
            }
        };
        match pollster::block_on(Gpu::new(window.clone())) {
            Ok(gpu) => {
                report(&Report::Ready {
                    scrgb_supported: gpu.scrgb_supported,
                    adapter: gpu.adapter_name.clone(),
                });
                self.gpu = Some(gpu);
            }
            Err(e) => {
                report(&Report::Error(format!("could not start the GPU renderer: {e:#}")));
                event_loop.exit();
                return;
            }
        }
        watch(&window, self.guarded.clone());
        self.window = Some(window);
        self.check_monitor();
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, cmd: Command) {
        match cmd {
            Command::Color(c) => {
                self.color = Some(c);
                self.redraw();
            }
            Command::Title(t) => {
                self.title = t;
                if let Some(w) = &self.window {
                    w.set_title(&self.title);
                }
            }
            Command::Fullscreen(on) => self.set_fullscreen(on),
            Command::Guard(on) => {
                self.guarded.store(on, Ordering::Relaxed);
                if let Some(w) = &self.window {
                    w.set_cursor_visible(!on);
                }
            }
            Command::Quit => event_loop.exit(),
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                report(&Report::Closed);
                event_loop.exit();
            }
            WindowEvent::Resized(size) => {
                if let Some(gpu) = &mut self.gpu {
                    gpu.resize(size.width, size.height);
                }
                self.check_monitor();
                self.redraw();
            }
            WindowEvent::Moved(_) | WindowEvent::ScaleFactorChanged { .. } => self.check_monitor(),
            WindowEvent::RedrawRequested => {
                let (Some(gpu), Some(color)) = (&mut self.gpu, self.color) else { return };
                if gpu.draw(color) {
                    if self.shown.replace(color) != Some(color) {
                        report(&Report::Shown(color));
                    }
                } else {
                    // The old color is still up: keep trying.
                    std::thread::sleep(RETRY);
                    self.redraw();
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
                let now = Instant::now();
                if self.last_click.is_some_and(|t| now - t < DOUBLE_CLICK) {
                    self.last_click = None;
                    let on = !self.is_fullscreen();
                    self.set_fullscreen(on);
                } else {
                    self.last_click = Some(now);
                }
            }
            WindowEvent::KeyboardInput { event, .. }
                if event.state == ElementState::Pressed && event.logical_key == Key::Named(NamedKey::Escape) =>
            {
                if self.is_fullscreen() {
                    self.set_fullscreen(false);
                } else {
                    report(&Report::Closed);
                    event_loop.exit();
                }
            }
            _ => {}
        }
    }
}

/// Keep an eye on whether anything hides the window, and tell the app.
///
/// Some things can't be kept from covering it: the Start menu and Alt+Tab
/// are above every ordinary window. The app then measures that color again.
fn watch(window: &Window, guarded: Arc<AtomicBool>) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    /// Short, so that a glimpse of something isn't missed.
    const EVERY: Duration = Duration::from_millis(30);
    /// How often to try to get back on top.
    const BRING_BACK: Duration = Duration::from_millis(500);

    let Ok(RawWindowHandle::Win32(handle)) = window.window_handle().map(|h| h.as_raw()) else { return };
    let handle = handle.hwnd.get();
    crate::platform::exclude_from_peek(handle);
    std::thread::spawn(move || {
        let mut covered = None;
        let mut brought_back = Instant::now();
        loop {
            std::thread::sleep(EVERY);
            let now = crate::platform::what_covers(handle);
            if now != covered {
                report(&now.clone().map_or(Report::Clear, Report::Covered));
                covered = now;
            }
            if covered.is_some() && guarded.load(Ordering::Relaxed) && brought_back.elapsed() >= BRING_BACK {
                brought_back = Instant::now();
                crate::platform::bring_back(handle);
            }
        }
    });
}

/// The renderer: a surface we only ever clear to one color.
struct Gpu {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    /// An 8-bit, non-sRGB-encoding format (so 128 stays 128).
    format_8bit: wgpu::TextureFormat,
    scrgb_supported: bool,
    adapter_name: String,
}

impl Gpu {
    async fn new(window: Arc<Window>) -> Result<Gpu> {
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        if cfg!(windows) {
            // scRGB presentation is implemented on the DX12 backend.
            desc.backends = wgpu::Backends::DX12;
        }
        let instance = wgpu::Instance::new(desc);
        let surface = instance.create_surface(window.clone())?;
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                compatible_surface: Some(&surface),
                ..Default::default()
            })
            .await
            .context("no GPU adapter can present to this window")?;
        let (device, queue) = adapter.request_device(&wgpu::DeviceDescriptor::default()).await?;

        let caps = surface.get_capabilities(&adapter);
        let format_8bit = [wgpu::TextureFormat::Bgra8Unorm, wgpu::TextureFormat::Rgba8Unorm]
            .into_iter()
            .find(|f| caps.formats.contains(f))
            .ok_or_else(|| anyhow!("the surface offers no plain 8-bit format"))?;
        let scrgb_supported = caps
            .color_spaces(wgpu::TextureFormat::Rgba16Float)
            .contains(wgpu::SurfaceColorSpaces::EXTENDED_SRGB_LINEAR);

        let size = window.inner_size();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: format_8bit,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            alpha_mode: caps.alpha_modes.first().copied().unwrap_or(wgpu::CompositeAlphaMode::Opaque),
            view_formats: Vec::new(),
        };
        surface.configure(&device, &config);
        Ok(Gpu {
            surface,
            device,
            queue,
            config,
            format_8bit,
            scrgb_supported,
            adapter_name: adapter.get_info().name,
        })
    }

    fn resize(&mut self, width: u32, height: u32) {
        if width > 0 && height > 0 {
            self.config.width = width;
            self.config.height = height;
            self.surface.configure(&self.device, &self.config);
        }
    }

    /// Switch between the 8-bit and the scRGB swapchain if needed.
    fn ensure_mode(&mut self, color: SwapColor) {
        let (format, space) = match color {
            SwapColor::ScRgb(_) if self.scrgb_supported => {
                (wgpu::TextureFormat::Rgba16Float, wgpu::SurfaceColorSpace::ExtendedSrgbLinear)
            }
            _ => (self.format_8bit, wgpu::SurfaceColorSpace::Auto),
        };
        if self.config.format != format || self.config.color_space != space {
            self.config.format = format;
            self.config.color_space = space;
            self.surface.configure(&self.device, &self.config);
        }
    }

    /// Show `color`. False if the screen wasn't ready for a new frame, as
    /// happens while Windows changes the display's mode or profile.
    fn draw(&mut self, color: SwapColor) -> bool {
        self.ensure_mode(color);
        let clear = match color {
            SwapColor::Srgb8([r, g, b]) => [r, g, b].map(|v| f64::from(v) / 255.0),
            SwapColor::ScRgb(c) if self.scrgb_supported => c.map(f64::from),
            // No scRGB: best effort, clip to sRGB and encode for the 8-bit path.
            SwapColor::ScRgb(c) => c.map(|v| crate::color::rgb_space::TransferFunction::Srgb.encode(f64::from(v).clamp(0.0, 1.0))),
        };
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t) | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.device, &self.config);
                return false;
            }
            _ => return false,
        };
        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("patch"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: clear[0],
                            g: clear[1],
                            b: clear[2],
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
        }
        self.queue.submit([encoder.finish()]);
        self.queue.present(frame);
        true
    }
}
