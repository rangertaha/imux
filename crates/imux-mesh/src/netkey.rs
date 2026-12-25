//! A private network's key: 32 bytes its nodes share, without which a
//! stranger cannot even finish a handshake. Written as libp2p's
//! `swarm.key` files are.

use std::fmt::{self, Write as _};
use std::str::FromStr;

use zeroize::Zeroizing;

const KIND: &str = "/key/swarm/psk/1.0.0/";
const ENCODING: &str = "/base16/";

/// The key: never shown but by [`NetworkKey::to_text`].
#[derive(Clone, PartialEq, Eq)]
pub struct NetworkKey(Zeroizing<[u8; 32]>);

impl NetworkKey {
    /// A new one.
    #[must_use]
    pub fn generate() -> Self {
        Self(Zeroizing::new(rand::random()))
    }

    /// Its bytes.
    #[must_use]
    pub fn bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Its text, for a key file.
    #[must_use]
    pub fn to_text(&self) -> String {
        let mut text = format!("{KIND}\n{ENCODING}\n");
        for byte in self.0.iter() {
            let _ = write!(text, "{byte:02x}");
        }
        text.push('\n');
        text
    }
}

impl fmt::Debug for NetworkKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("NetworkKey(..)")
    }
}

impl FromStr for NetworkKey {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let mut lines = text.lines();
        let (Some(kind), Some(encoding), Some(hex)) = (lines.next(), lines.next(), lines.next())
        else {
            return Err("not a network key: three lines are wanted".to_owned());
        };
        if kind != KIND {
            return Err(format!("not a network key: it begins with {KIND}"));
        }
        if encoding != ENCODING {
            return Err(format!("only {ENCODING} is read"));
        }
        let hex = hex.trim_end().as_bytes();
        let mut key = Zeroizing::new([0; 32]);
        if hex.len() != 2 * key.len() {
            return Err("a network key has 64 hex digits".to_owned());
        }
        let digit = |byte: u8| char::from(byte).to_digit(16);
        for (byte, pair) in key.iter_mut().zip(hex.as_chunks::<2>().0) {
            *byte = pair
                .iter()
                .try_fold(0, |sum, &hex| Some(sum * 16 + digit(hex)?))
                .and_then(|value| u8::try_from(value).ok())
                .ok_or("a network key has only hex digits")?;
        }
        Ok(Self(key))
    }
}

#[cfg(test)]
mod tests {
    #![expect(clippy::unwrap_used, reason = "tests")]
    use super::*;

    #[test]
    fn a_key_reads_back_and_is_never_shown() {
        let key = NetworkKey::generate();
        let text = key.to_text();
        assert_eq!(text.parse::<NetworkKey>().unwrap(), key);
        let hex = text.lines().nth(2).unwrap();
        // Upper case, and more after it, as other programs write it.
        let other = format!("{KIND}\n{ENCODING}\n{}  \nmore\n", hex.to_uppercase());
        assert_eq!(other.parse::<NetworkKey>().unwrap(), key);
        assert!(!format!("{key:?}").contains(hex));
    }

    #[test]
    fn what_is_no_key_is_refused() {
        let hex = "ab".repeat(32);
        for text in [
            String::new(),
            format!("{KIND}\n{ENCODING}\n"),
            format!("/key/other/\n{ENCODING}\n{hex}\n"),
            format!("{KIND}\n/base64/\n{hex}\n"),
            format!("{KIND}\n{ENCODING}\n{}\n", &hex[2..]),
            format!("{KIND}\n{ENCODING}\n+a{}\n", &hex[2..]),
            format!("{KIND}\n{ENCODING}\né{}\n", &hex[2..]),
        ] {
            assert!(text.parse::<NetworkKey>().is_err(), "{text}");
        }
    }
}
