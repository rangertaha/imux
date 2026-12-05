//! Keys on tokens, over PKCS#11: a `YubiKey`'s PIV slots (through
//! `libykcs11`), or any token (`SoftHSM` in tests). P-256 keys that never
//! leave the token: it signs, imux never sees them.

use std::path::Path;

use cryptoki::context::{CInitializeArgs, CInitializeFlags, Pkcs11};
use cryptoki::mechanism::Mechanism;
use cryptoki::object::{Attribute, AttributeType, ObjectClass, ObjectHandle};
use cryptoki::session::{Session, UserType};
use cryptoki::types::AuthPin;
use libp2p::identity::PublicKey;
use sha2::Digest as _;

use crate::cert::Signer;

/// A key on a token, logged in.
pub struct Token {
    // Kept for as long as the session is.
    _context: Pkcs11,
    session: Session,
    key: ObjectHandle,
    public: PublicKey,
}

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Token")
            .field("public", &self.public)
            .finish_non_exhaustive()
    }
}

/// The object ID of a key on a token: a PIV slot's as `libykcs11` gives
/// it (`9a` 1, `9c` 2, `9d` 3, `9e` 4), or `id:HEX`.
pub fn key_id(slot: &str) -> Result<Vec<u8>, String> {
    match slot {
        "9a" => Ok(vec![1]),
        "9c" => Ok(vec![2]),
        "9d" => Ok(vec![3]),
        "9e" => Ok(vec![4]),
        _ => slot
            .strip_prefix("id:")
            .filter(|hex| {
                !hex.is_empty() && hex.len() % 2 == 0 && hex.bytes().all(|b| b.is_ascii_hexdigit())
            })
            .and_then(|hex| {
                (0..hex.len())
                    .step_by(2)
                    .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).ok())
                    .collect()
            })
            .ok_or_else(|| format!("{slot}: a PIV slot (9a, 9c, 9d, 9e) or id:HEX")),
    }
}

impl Token {
    /// The key in `slot` of the first token `module` finds, logged in
    /// with `pin`.
    pub fn open(module: &Path, slot: &str, pin: &str) -> Result<Self, String> {
        let shown = module.display();
        let context = Pkcs11::new(module).map_err(|err| format!("{shown}: {err}"))?;
        match context.initialize(CInitializeArgs::new(CInitializeFlags::OS_LOCKING_OK)) {
            Ok(())
            | Err(cryptoki::error::Error::Pkcs11(
                cryptoki::error::RvError::CryptokiAlreadyInitialized,
                _,
            )) => {}
            Err(err) => return Err(format!("{shown}: {err}")),
        }
        let token = *context
            .get_slots_with_token()
            .map_err(|err| format!("{shown}: {err}"))?
            .first()
            .ok_or_else(|| format!("{shown}: no token (is the YubiKey in?)"))?;
        let session = context
            .open_ro_session(token)
            .map_err(|err| format!("{shown}: {err}"))?;
        session
            .login(UserType::User, Some(&AuthPin::from(pin.to_owned())))
            .map_err(|err| format!("{shown}: the PIN: {err}"))?;
        let id = key_id(slot)?;
        let find = |class| {
            session
                .find_objects(&[Attribute::Class(class), Attribute::Id(id.clone())])
                .map_err(|err| format!("{shown}: {err}"))
                .and_then(|found| {
                    found
                        .first()
                        .copied()
                        .ok_or_else(|| format!("{shown}: no key in {slot}"))
                })
        };
        let key = find(ObjectClass::PRIVATE_KEY)?;
        let point = session
            .get_attributes(find(ObjectClass::PUBLIC_KEY)?, &[AttributeType::EcPoint])
            .map_err(|err| format!("{shown}: {err}"))?
            .into_iter()
            .find_map(|attribute| match attribute {
                Attribute::EcPoint(point) => Some(point),
                _ => None,
            })
            .ok_or_else(|| format!("{shown}: the key in {slot} is not an EC key"))?;
        let public = public_of_point(&point)?;
        Ok(Self {
            _context: context,
            session,
            key,
            public,
        })
    }
}

/// A P-256 public key from a token's `CKA_EC_POINT`: the point, often in
/// a DER OCTET STRING.
fn public_of_point(point: &[u8]) -> Result<PublicKey, String> {
    let sec1 = match point {
        [0x04, 0x41, rest @ ..] if rest.len() == 65 => rest,
        point => point,
    };
    libp2p::identity::ecdsa::PublicKey::try_from_bytes(sec1)
        .map(PublicKey::from)
        .map_err(|err| format!("the token's key is not P-256: {err}"))
}

impl Signer for Token {
    fn public(&self) -> PublicKey {
        self.public.clone()
    }

    /// Signed on the token: ECDSA over SHA-256, as libp2p checks it (DER).
    fn sign(&self, message: &[u8]) -> Result<Vec<u8>, String> {
        let digest = sha2::Sha256::digest(message);
        let raw = self
            .session
            .sign(&Mechanism::Ecdsa, self.key, &digest)
            .map_err(|err| format!("the token: {err}"))?;
        let signature = p256::ecdsa::Signature::from_slice(&raw)
            .map_err(|err| format!("the token's signature: {err}"))?;
        Ok(signature.to_der().as_bytes().to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn piv_slots_and_ids_name_keys() {
        assert_eq!(key_id("9c"), Ok(vec![2]));
        assert_eq!(key_id("id:0a0b"), Ok(vec![10, 11]));
        assert!(key_id("9z").is_err());
        assert!(key_id("id:abc").is_err());
        // Not hex, nor sliced inside a character.
        assert!(key_id("id:+1").is_err());
        assert!(key_id("id:é0").is_err());
    }
}
