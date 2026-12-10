//! A background thread that owns the instrument.
//!
//! Measurements take from a fraction of a second to several seconds, so they
//! must not run on the UI thread. The UI sends [`Request`]s and receives
//! [`Event`]s over channels; the worker wakes the UI whenever it sends one.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};

use crate::color::calibration::Calibration;
use crate::device::eeprom::SensorCurves;
use crate::device::measure::MeasureSettings;
use crate::device::Identity;
use crate::session::{Measurement, Session, SessionError, UnlockPolicy};

/// What the UI can ask for.
#[derive(Debug, Clone)]
pub enum Request {
    Connect(UnlockPolicy),
    UseGeneric,
    UseCcss(PathBuf),
    /// Take a reading. `tag` comes back with the result so the UI knows what
    /// it was for.
    Measure { tag: u64, settings: MeasureSettings },
    /// Measure the room's light through the diffuser.
    MeasureAmbient { tag: u64 },
}

/// What the worker reports back.
#[derive(Debug, Clone)]
pub enum Event {
    Busy(String),
    Connected {
        identity: Identity,
        curves: SensorCurves,
    },
    Locked {
        identity: Identity,
    },
    CalibrationChanged(Calibration),
    Measured {
        tag: u64,
        measurement: Measurement,
    },
    Failed {
        tag: Option<u64>,
        message: String,
    },
}

/// The UI's handle to the worker.
pub struct Worker {
    requests: Sender<Request>,
    events: Receiver<Event>,
}

impl Worker {
    /// Start the worker. `wake` is called after every event (to repaint the UI).
    pub fn spawn(wake: impl Fn() + Send + 'static) -> Worker {
        let (req_tx, req_rx) = channel::<Request>();
        let (ev_tx, ev_rx) = channel::<Event>();
        std::thread::Builder::new()
            .name("colorimeter".into())
            .spawn(move || run(req_rx, ev_tx, wake))
            .expect("spawn worker thread");
        Worker {
            requests: req_tx,
            events: ev_rx,
        }
    }

    pub fn send(&self, request: Request) {
        // If the worker died the UI shows the last error; nothing to do here.
        let _ = self.requests.send(request);
    }

    /// All events that arrived since the last call.
    pub fn poll(&self) -> Vec<Event> {
        self.events.try_iter().collect()
    }
}

fn run(requests: Receiver<Request>, events: Sender<Event>, wake: impl Fn()) {
    let emit = |e: Event| {
        let _ = events.send(e);
        wake();
    };
    let mut session: Option<Session> = None;

    for request in requests {
        match request {
            Request::Connect(policy) => {
                session = None; // release the device first
                let msg = match policy {
                    UnlockPolicy::AllowArgyll => "Connecting (running ArgyllCMS spotread to unlock)…",
                    UnlockPolicy::UserKeysOnly => "Connecting…",
                };
                emit(Event::Busy(msg.into()));
                match Session::connect(policy) {
                    Ok(s) => {
                        emit(Event::Connected {
                            identity: s.identity().clone(),
                            curves: s.sensor_curves().clone(),
                        });
                        emit(Event::CalibrationChanged(s.calibration().clone()));
                        session = Some(s);
                    }
                    Err(SessionError::Locked { identity }) => emit(Event::Locked { identity: *identity }),
                    Err(e) => emit(Event::Failed {
                        tag: None,
                        message: e.to_string(),
                    }),
                }
            }
            Request::UseGeneric | Request::UseCcss(_) => {
                let Some(s) = session.as_mut() else { continue };
                let result = match &request {
                    Request::UseCcss(path) => s.use_ccss(path),
                    _ => s.use_generic(),
                };
                match result {
                    Ok(()) => emit(Event::CalibrationChanged(s.calibration().clone())),
                    Err(e) => emit(Event::Failed {
                        tag: None,
                        message: e.to_string(),
                    }),
                }
            }
            Request::Measure { tag, .. } | Request::MeasureAmbient { tag } => {
                let Some(s) = session.as_mut() else {
                    emit(Event::Failed {
                        tag: Some(tag),
                        message: "No instrument connected.".into(),
                    });
                    continue;
                };
                let result = match &request {
                    Request::Measure { settings, .. } => s.measure(settings),
                    _ => s.measure_ambient(&MeasureSettings::ambient()),
                };
                match result {
                    Ok(measurement) => emit(Event::Measured { tag, measurement }),
                    Err(e) => emit(Event::Failed {
                        tag: Some(tag),
                        message: e.to_string(),
                    }),
                }
            }
        }
    }
}
