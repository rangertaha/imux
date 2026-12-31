//! Keys on tokens, over PKCS#11: a `YubiKey`'s PIV slots (through
//! `libykcs11`), or any token (`SoftHSM` in tests). P-256 keys that never
//! leave the token: it signs, and agrees a secret (ECDH) to open what was
//! sealed to it; imux never sees them.

use std::path::Path;

use crate::identity::PublicKey;
use cryptoki::context::{CInitializeArgs, CInitializeFlags, Pkcs11};
use cryptoki::mechanism::Mechanism;
use cryptoki::mechanism::elliptic_curve::{EcKdf, Ecdh1DeriveParams};
use cryptoki::object::{Attribute, AttributeType, KeyType, ObjectClass, ObjectHandle};
use cryptoki::session::{Session, UserType};
use cryptoki::types::AuthPin;
use sha2::Digest as _;

use crate::cert::Signer;

/// A key on a token, logged in.
pub struct Token {
    // Kept for as long as the session is.
    _context: Pkcs11,
    session: Session,
    /// The private key: none when it cannot be seen (no PIN given, and
    /// the token shows it only once logged in).
    key: Option<ObjectHandle>,
    public: PublicKey,
    /// The public key's point, SEC1 uncompressed (65 bytes).
    point: Vec<u8>,
    slot: String,
    /// The PIN it was opened with: a `YubiKey` that waited for a touch in
    /// vain logs the session out, and it is logged in again with it.
    pin: Option<String>,
}

/// How many times a touch is asked for before a signature is given up.
pub const TOUCH_TRIES: u32 = 3;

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

/// The chain kept in `slot`'s certificate on the first token `module`
/// finds ([`crate::slotcert`]): read with no PIN, a certificate being
/// public.
pub fn chain_in(module: &Path, slot: &str) -> Result<String, String> {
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
    let found = session
        .find_objects(&[
            Attribute::Class(ObjectClass::CERTIFICATE),
            Attribute::Id(key_id(slot)?),
        ])
        .map_err(|err| format!("{shown}: {err}"))?;
    let cert = found
        .first()
        .copied()
        .ok_or_else(|| format!("{slot}: no certificate (imux mesh key chain put)"))?;
    let der = session
        .get_attributes(cert, &[AttributeType::Value])
        .map_err(|err| format!("{shown}: {err}"))?
        .into_iter()
        .find_map(|attribute| match attribute {
            Attribute::Value(der) => Some(der),
            _ => None,
        })
        .ok_or_else(|| format!("{slot}: an empty certificate"))?;
    match crate::slotcert::chain_of(&der)? {
        Some(Some(chain)) => Ok(chain),
        Some(None) => Err(format!(
            "{slot}: no chain yet (imux mesh key chain put FILE --slot {slot})"
        )),
        None => Err(format!("{slot}: its certificate is not imux's")),
    }
}

/// In the error of a token whose PIN was not taken.
pub(crate) const PIN_REFUSED: &str = ": the PIN: ";

impl Token {
    /// The key in `slot` of the first token `module` finds, logged in
    /// with `pin` when one is given (a slot with no PIN asked, a
    /// `YubiKey`'s made so, needs none).
    pub fn open(module: &Path, slot: &str, pin: Option<&str>) -> Result<Self, String> {
        Self::open_to(module, slot, pin, None)
    }

    /// As [`Self::open`], on the token whose key in `slot` has point
    /// `want` (SEC1) when one is wanted: with two `YubiKey`s in, the one
    /// a key was sealed to, found before any PIN is tried (a wrong
    /// token's PIN tries are its own, three and it locks).
    pub fn open_to(
        module: &Path,
        slot: &str,
        pin: Option<&str>,
        want: Option<&[u8]>,
    ) -> Result<Self, String> {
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
        let tokens = context
            .get_slots_with_token()
            .map_err(|err| format!("{shown}: {err}"))?;
        let token = match want {
            None => tokens.first().copied(),
            // The public point is read with no PIN.
            Some(want) => tokens.iter().copied().find(|token| {
                context.open_ro_session(*token).is_ok_and(|session| {
                    point_in(&session, slot).is_ok_and(|point| sec1_of(&point) == want)
                })
            }),
        }
        .ok_or_else(|| match want {
            None => format!("{shown}: no token (is the YubiKey in?)"),
            Some(_) => format!(
                "{shown}: none of the tokens in holds the key in {slot} this was sealed to (the YubiKey it was sealed to in?)"
            ),
        })?;
        let session = context
            .open_ro_session(token)
            .map_err(|err| format!("{shown}: {err}"))?;
        if let Some(pin) = pin {
            session
                .login(UserType::User, Some(&AuthPin::from(pin.to_owned())))
                .map_err(|err| {
                    use cryptoki::error::{Error, RvError};
                    // Only the PIN's own fault is told as one: any other
                    // (the token pulled out, busy) may pass.
                    let its = matches!(
                        err,
                        Error::Pkcs11(
                            RvError::PinIncorrect
                                | RvError::PinInvalid
                                | RvError::PinLenRange
                                | RvError::PinExpired
                                | RvError::PinLocked,
                            _
                        )
                    );
                    let what = if its { PIN_REFUSED } else { ": the login: " };
                    format!("{shown}{what}{err}")
                })?;
        }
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
        let key = find(ObjectClass::PRIVATE_KEY).ok();
        if key.is_none() && pin.is_some() {
            find(ObjectClass::PRIVATE_KEY)?;
        }
        let point = point_in(&session, slot).map_err(|err| format!("{shown}: {err}"))?;
        let point = sec1_of(&point).to_vec();
        let public = public_of_point(&point)?;
        Ok(Self {
            _context: context,
            session,
            key,
            public,
            point,
            slot: slot.to_owned(),
            pin: pin.map(str::to_owned),
        })
    }

    /// The public key's point, SEC1 uncompressed: what is sealed to.
    #[must_use]
    pub fn point(&self) -> &[u8] {
        &self.point
    }

    fn private(&self) -> Result<ObjectHandle, String> {
        self.key.ok_or_else(|| {
            format!(
                "the key in {} is not shown without the PIN (IMUX_PKCS11_PIN, or imux mesh unlock)",
                self.slot
            )
        })
    }

    /// The secret agreed (ECDH, P-256) with the point `other`, SEC1
    /// uncompressed: its x coordinate, as the token derives it. A
    /// `YubiKey` made to want a touch waits for one.
    pub fn agree(&self, other: &[u8]) -> Result<Vec<u8>, String> {
        let params = Ecdh1DeriveParams::new(EcKdf::null(), other);
        let template = [
            Attribute::Class(ObjectClass::SECRET_KEY),
            Attribute::KeyType(KeyType::GENERIC_SECRET),
            Attribute::Token(false),
            Attribute::Sensitive(false),
            Attribute::Extractable(true),
            Attribute::ValueLen(32.into()),
        ];
        let derived = self
            .session
            .derive_key(&Mechanism::Ecdh1Derive(params), self.private()?, &template)
            .map_err(|err| format!("the token's agreement: {err}"))?;
        let value = self
            .session
            .get_attributes(derived, &[AttributeType::Value])
            .map_err(|err| format!("the token's agreement: {err}"))?
            .into_iter()
            .find_map(|attribute| match attribute {
                Attribute::Value(value) => Some(value),
                _ => None,
            });
        let _ = self.session.destroy_object(derived);
        value.ok_or_else(|| "the token's agreement: no value".to_owned())
    }
}

/// A token's `CKA_EC_POINT` as the point itself, out of the DER OCTET
/// STRING it often comes in.
fn sec1_of(point: &[u8]) -> &[u8] {
    match point {
        [0x04, 0x41, rest @ ..] if rest.len() == 65 => rest,
        point => point,
    }
}

/// A P-256 public key from a token's `CKA_EC_POINT`: the point, often in
/// a DER OCTET STRING.
pub(crate) fn public_of_point(point: &[u8]) -> Result<PublicKey, String> {
    let sec1 = sec1_of(point);
    PublicKey::ecdsa_from_point(sec1).map_err(|err| format!("the token's key is not P-256: {err}"))
}

impl Signer for Token {
    fn public(&self) -> PublicKey {
        self.public
    }

    /// Signed on the token: ECDSA over SHA-256, as peers check it (DER).
    /// A key that asks for a touch waits about 15 seconds for one; one
    /// that never came (the session logged out, as a `YubiKey` answers
    /// it) is asked for again, [`TOUCH_TRIES`] in all.
    fn sign(&self, message: &[u8]) -> Result<Vec<u8>, String> {
        let digest = sha2::Sha256::digest(message);
        let key = self.private()?;
        for tried in 1..=TOUCH_TRIES {
            if tried == 1 {
                imux_kernel::complain!(
                    "imux mesh: touch the YubiKey if it blinks (it waits about 15 seconds)"
                );
            } else {
                imux_kernel::complain!(
                    "imux mesh: no touch came in time: touch it now ({tried} of {TOUCH_TRIES})"
                );
                if let Some(pin) = &self.pin {
                    let _ = self
                        .session
                        .login(UserType::User, Some(&AuthPin::from(pin.clone())));
                }
            }
            match self.session.sign(&Mechanism::Ecdsa, key, &digest) {
                Ok(raw) => {
                    let signature = p256::ecdsa::Signature::from_slice(&raw)
                        .map_err(|err| format!("the token's signature: {err}"))?;
                    return Ok(signature.to_der().as_bytes().to_vec());
                }
                Err(cryptoki::error::Error::Pkcs11(
                    cryptoki::error::RvError::UserNotLoggedIn,
                    _,
                )) if self.pin.is_some() => {}
                Err(err) => return Err(format!("the token: {err}")),
            }
        }
        Err(format!(
            "the token: not signed, no touch came ({TOUCH_TRIES} tries of about 15 seconds)"
        ))
    }
}

/// The EC point of the public key in `slot` on `session`'s token, as the
/// token gives it (read with no PIN).
fn point_in(session: &cryptoki::session::Session, slot: &str) -> Result<Vec<u8>, String> {
    let id = key_id(slot)?;
    let public = session
        .find_objects(&[Attribute::Class(ObjectClass::PUBLIC_KEY), Attribute::Id(id)])
        .map_err(|err| err.to_string())?
        .first()
        .copied()
        .ok_or_else(|| format!("no key in {slot}"))?;
    session
        .get_attributes(public, &[AttributeType::EcPoint])
        .map_err(|err| err.to_string())?
        .into_iter()
        .find_map(|attribute| match attribute {
            Attribute::EcPoint(point) => Some(point),
            _ => None,
        })
        .ok_or_else(|| format!("the key in {slot} is not an EC key"))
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
