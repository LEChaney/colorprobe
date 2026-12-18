//! The unlock handshake.
//!
//! i1Display Pro family instruments start "locked": they refuse to measure
//! until the host answers a challenge. Each OEM variant (X-Rite retail,
//! Calibrite, NEC, HP, ...) answers to its own 64-bit key, so the software
//! that ships with a branded instrument can only drive that brand.
//!
//! **This repository deliberately ships no keys.** The instrument vendor has
//! asked open-source projects not to publish them, so you provide the key for
//! your own instrument yourself (see [`load_user_keys`]). The algorithm that
//! turns a challenge plus a key into a response is described below; it was
//! reverse engineered by Graeme Gill for ArgyllCMS.

use std::path::PathBuf;

use thiserror::Error;

use super::protocol::{PACKET_LEN, Packet};

/// The byte the instrument puts in reply byte 2 when unlocking worked.
pub const UNLOCK_OK: u8 = 0x77;

/// Environment variable holding one or more keys (comma or whitespace separated).
pub const KEY_ENV_VAR: &str = "COLORPROBE_UNLOCK_KEYS";

/// A 64-bit unlock key, stored as the two 32-bit words the algorithm uses.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct UnlockKey {
    pub k0: u32,
    pub k1: u32,
}

// Keys are secrets of a sort; keep them out of debug logs.
impl std::fmt::Debug for UnlockKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("UnlockKey(..)")
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum KeyParseError {
    #[error("an unlock key must be 16 hex digits (two 32-bit words), got {0:?}")]
    BadFormat(String),
}

impl std::str::FromStr for UnlockKey {
    type Err = KeyParseError;

    /// Parse `"0123456789abcdef"` or `"01234567 89abcdef"` or
    /// `"0x01234567,0x89abcdef"`: the first word is `k0`, the second `k1`.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let digits: String = s
            .replace("0x", "")
            .replace("0X", "")
            .chars()
            .filter(|c| !c.is_whitespace() && *c != ',' && *c != '_')
            .collect();
        let bad = || KeyParseError::BadFormat(s.to_owned());
        if digits.len() != 16 {
            return Err(bad());
        }
        let k0 = u32::from_str_radix(&digits[..8], 16).map_err(|_| bad())?;
        let k1 = u32::from_str_radix(&digits[8..], 16).map_err(|_| bad())?;
        Ok(UnlockKey { k0, k1 })
    }
}

/// Name of the key file, in the config folder or next to colorprobe.
const KEY_FILE_NAME: &str = "unlock_keys.txt";

/// Where the key file lives: `<config dir>/colorprobe/unlock_keys.txt`.
pub fn key_file_path() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA")
        .or_else(|| std::env::var_os("XDG_CONFIG_HOME"))
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("colorprobe").join(KEY_FILE_NAME))
}

/// Collect the user's keys from the environment variable and the key file.
///
/// The key file is read from the config folder and from colorprobe's own
/// folder. It holds one key per line; `#` starts a comment.
pub fn load_user_keys() -> Vec<UnlockKey> {
    let mut text = std::env::var(KEY_ENV_VAR).unwrap_or_default().replace(',', "\n");
    let beside_app = crate::portable::app_dir().map(|dir| dir.join(KEY_FILE_NAME));
    for path in [key_file_path(), beside_app].into_iter().flatten() {
        if let Ok(file) = std::fs::read_to_string(path) {
            text.push('\n');
            text.push_str(&file);
        }
    }
    text.lines()
        .map(|line| line.split('#').next().unwrap_or("").trim())
        .filter(|line| !line.is_empty())
        .filter_map(|line| line.parse().ok())
        .collect()
}

/// Compute the unlock request packet from the challenge reply and a key.
///
/// Step by step:
/// 1. The challenge reply hides 8 bytes at offsets 35..43, each XORed with
///    reply byte 3. Undo that XOR.
/// 2. Pack those bytes, in a scrambled order, into two 32-bit words.
/// 3. Mix the words with the negated key words by subtraction and
///    multiplication (all arithmetic wraps at 32 bits).
/// 4. Add up all challenge bytes and all bytes of the negated key; the low
///    two bytes of that sum are used as small offsets.
/// 5. Pick 16 bytes out of the mixed words, nudge each by an offset, XOR
///    them with reply byte 2, and place them at request offsets 24..40.
pub fn unlock_response(key: UnlockKey, challenge: &Packet) -> Packet {
    // Step 1: recover the challenge bytes.
    let sc: [u8; 8] = std::array::from_fn(|i| challenge[3] ^ challenge[35 + i]);
    let b = |i: usize| u32::from(sc[i]);

    // Step 2: pack them.
    let ci0 = (b(3) << 24) | (b(0) << 16) | (b(4) << 8) | b(6);
    let ci1 = (b(1) << 24) | (b(7) << 16) | (b(2) << 8) | b(5);

    // Step 3: mix with the negated key.
    let nk0 = key.k0.wrapping_neg();
    let nk1 = key.k1.wrapping_neg();
    let co = [
        nk0.wrapping_sub(ci1),
        nk1.wrapping_sub(ci0),
        ci1.wrapping_mul(nk0),
        ci0.wrapping_mul(nk1),
    ];

    // Step 4: checksum-style offsets.
    let sum: u32 = sc.iter().map(|&x| u32::from(x)).sum::<u32>()
        + nk0.to_le_bytes().iter().map(|&x| u32::from(x)).sum::<u32>()
        + nk1.to_le_bytes().iter().map(|&x| u32::from(x)).sum::<u32>();
    let s0 = (sum & 0xff) as u8;
    let s1 = ((sum >> 8) & 0xff) as u8;

    // Step 5: pick bytes. Each entry: (which co word, byte shift, offset, add?)
    let byte = |word: usize, shift: u32| (co[word] >> shift) as u8;
    let sr: [u8; 16] = [
        byte(0, 16).wrapping_add(s0),
        byte(2, 8).wrapping_sub(s1),
        byte(3, 0).wrapping_add(s1),
        byte(1, 16).wrapping_add(s0),
        byte(2, 16).wrapping_sub(s1),
        byte(3, 16).wrapping_sub(s0),
        byte(1, 24).wrapping_sub(s0),
        byte(0, 0).wrapping_sub(s1),
        byte(3, 8).wrapping_add(s0),
        byte(2, 24).wrapping_sub(s1),
        byte(0, 8).wrapping_add(s0),
        byte(1, 8).wrapping_sub(s1),
        byte(1, 0).wrapping_add(s1),
        byte(3, 24).wrapping_add(s1),
        byte(2, 0).wrapping_add(s0),
        byte(0, 24).wrapping_sub(s0),
    ];

    let mut request = [0u8; PACKET_LEN];
    request[0] = super::protocol::Command::LockResponse.major();
    for (i, value) in sr.iter().enumerate() {
        request[24 + i] = challenge[2] ^ value;
    }
    request
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_key_formats() {
        let a: UnlockKey = "0123456789abcdef".parse().unwrap();
        let b: UnlockKey = "0x01234567, 0x89ABCDEF".parse().unwrap();
        assert_eq!(a, b);
        assert_eq!(a.k0, 0x0123_4567);
        assert_eq!(a.k1, 0x89ab_cdef);
        assert!("1234".parse::<UnlockKey>().is_err());
    }

    #[test]
    fn response_only_touches_bytes_24_to_40() {
        let key = UnlockKey { k0: 1, k1: 2 };
        let mut challenge = [0u8; PACKET_LEN];
        challenge[2] = 0x5a;
        challenge[3] = 0xa5;
        for i in 0..8 {
            challenge[35 + i] = i as u8 * 17;
        }
        let r = unlock_response(key, &challenge);
        assert_eq!(r[0], 0x9a);
        assert!(r[1..24].iter().all(|&b| b == 0));
        assert!(r[40..].iter().all(|&b| b == 0));
    }

    #[test]
    fn response_is_deterministic_and_key_dependent() {
        let challenge = [7u8; PACKET_LEN];
        let a = unlock_response(UnlockKey { k0: 1, k1: 2 }, &challenge);
        let b = unlock_response(UnlockKey { k0: 1, k1: 2 }, &challenge);
        let c = unlock_response(UnlockKey { k0: 3, k1: 2 }, &challenge);
        assert_eq!(a, b);
        assert_ne!(a, c);
    }
}
