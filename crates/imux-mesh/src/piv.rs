//! A `YubiKey`'s PIV applet over PC/SC: keys made on it, with the PIN and
//! touch policies asked, and chains kept in its slots ([`crate::slotcert`]).
//!
//! PKCS#11 ([`crate::token`]) signs and unlocks with a key already there;
//! it cannot set a `YubiKey`'s policies, so making a key, and writing the
//! certificate that carries a chain, talk to the applet itself. Each needs
//! the management key (the factory one unless `IMUX_PIV_MGM` gives it, as
//! hex) and the PIN, and a touch when the key's touch policy asks for it:
//! the slot's certificate is signed by the slot's key.

use std::str::FromStr as _;
use std::time::Duration;

use serde_json::{Value, json};

use crate::token::TOUCH_TRIES;
use x509_cert::der::Encode as _;
use x509_cert::name::Name;
use x509_cert::serial_number::SerialNumber;
use x509_cert::time::Validity;
use yubikey::certificate::Certificate;
use yubikey::piv::{AlgorithmId, SlotId};
use yubikey::{MgmKey, PinPolicy, TouchPolicy, YubiKey};

use crate::slotcert;

/// The slots a person's or a node's key goes in.
pub const SLOTS: [&str; 4] = ["9a", "9c", "9d", "9e"];

/// How long a slot's certificate says it lasts: it vouches for nothing
/// (the chain in it does), so long.
const YEARS: u64 = 20;

/// A slot by its name.
fn slot(name: &str) -> Result<SlotId, String> {
    match name.to_ascii_lowercase().as_str() {
        "9a" => Ok(SlotId::Authentication),
        "9c" => Ok(SlotId::Signature),
        "9d" => Ok(SlotId::KeyManagement),
        "9e" => Ok(SlotId::CardAuthentication),
        _ => Err(format!("{name}: a PIV slot, 9a, 9c, 9d or 9e")),
    }
}

/// A PIN policy by its name.
pub fn pin_policy(name: &str) -> Result<PinPolicy, String> {
    match name {
        "never" => Ok(PinPolicy::Never),
        "once" => Ok(PinPolicy::Once),
        "always" => Ok(PinPolicy::Always),
        _ => Err(format!("{name}: a PIN policy, never, once or always")),
    }
}

/// A touch policy by its name.
pub fn touch_policy(name: &str) -> Result<TouchPolicy, String> {
    match name {
        "never" => Ok(TouchPolicy::Never),
        "always" => Ok(TouchPolicy::Always),
        "cached" => Ok(TouchPolicy::Cached),
        _ => Err(format!("{name}: a touch policy, never, always or cached")),
    }
}

/// The `YubiKey` plugged in (`serial`'s, when more than one is).
fn open(serial: Option<u32>) -> Result<YubiKey, String> {
    let found = match serial {
        Some(serial) => YubiKey::open_by_serial(serial.into()),
        None => YubiKey::open(),
    };
    found.map_err(|err| match err {
        yubikey::Error::NotFound => "no YubiKey found (is it in? is pcscd running?)".to_owned(),
        yubikey::Error::PcscError { .. } => {
            format!("{err}: more than one YubiKey? --serial picks one; is pcscd running?")
        }
        err => err.to_string(),
    })
}

/// The management key: `IMUX_PIV_MGM` (hex) when set, else the factory
/// one; `yubikey` authenticated with it.
fn manage(yubikey: &mut YubiKey) -> Result<(), String> {
    let key = match std::env::var("IMUX_PIV_MGM") {
        Ok(hex) => {
            let bytes =
                crate::vault::hex(hex.trim()).ok_or("IMUX_PIV_MGM: the management key, as hex")?;
            MgmKey::from_bytes(bytes, None).map_err(|err| format!("IMUX_PIV_MGM: {err}"))?
        }
        Err(_) => MgmKey::get_default(yubikey).map_err(|err| err.to_string())?,
    };
    yubikey.authenticate(&key).map_err(|_| {
        "the management key was refused: not the factory one? give it in IMUX_PIV_MGM (hex)"
            .to_owned()
    })
}

/// The PIN checked.
fn pin(yubikey: &mut YubiKey, pin: &str) -> Result<(), String> {
    yubikey
        .verify_pin(pin.as_bytes())
        .map_err(|err| format!("the PIN: {err}"))
}

/// Whether `slot` holds a key: a certificate there, or a key made on the
/// `YubiKey` (its attestation).
fn holds(yubikey: &mut YubiKey, slot: SlotId) -> bool {
    Certificate::read(yubikey, slot).is_ok() || yubikey::piv::attest(yubikey, slot).is_ok()
}

/// The slot's certificate written anew: of `public`, the slot's key,
/// signed by it, named `name`, carrying `chain` (none: the mark alone).
/// The PIN given before; a touch when the key asks for one, asked again
/// when none came in time ([`TOUCH_TRIES`] in all).
fn certify(
    yubikey: &mut YubiKey,
    slot: SlotId,
    public: &x509_cert::spki::SubjectPublicKeyInfoOwned,
    name: &str,
    chain: Option<&str>,
) -> Result<(), String> {
    let subject = Name::from_str(&format!("CN=imux {}", name.replace(['=', ',', '+'], " ")))
        .map_err(|err| format!("the certificate's name: {err}"))?;
    let validity = Validity::from_now(Duration::from_secs(YEARS * 365 * 24 * 3600))
        .map_err(|err| err.to_string())?;
    let serial: [u8; 16] = rand::random();
    // A positive serial number: its first bit clear.
    let mut serial = serial;
    serial[0] &= 0x7f;
    let serial = SerialNumber::new(&serial).map_err(|err| err.to_string())?;
    for tried in 1..=TOUCH_TRIES {
        if tried == 1 {
            imux_kernel::complain!(
                "imux mesh: touch the YubiKey when it blinks (it waits about 15 seconds)"
            );
        } else {
            imux_kernel::complain!(
                "imux mesh: no touch came in time: touch it now ({tried} of {TOUCH_TRIES})"
            );
        }
        let comment = slotcert::comment(chain);
        match Certificate::generate_self_signed::<_, p256::NistP256>(
            yubikey,
            slot,
            serial.clone(),
            validity,
            subject.clone(),
            public.clone(),
            |builder| {
                builder
                    .add_extension(slotcert::Comment(comment))
                    .map_err(|_| x509_cert::der::ErrorKind::Failed.into())
            },
        ) {
            Ok(_) => return Ok(()),
            // What a signature not made comes back as: a touch that never
            // came, most often.
            Err(yubikey::Error::KeyError) => {}
            Err(err) => return Err(format!("the slot's certificate: {err}")),
        }
    }
    Err(format!(
        "the slot's certificate: not signed, no touch came ({TOUCH_TRIES} tries of about 15 seconds)"
    ))
}

/// `imux mesh key new --yubikey`: a P-256 key made on the `YubiKey` in
/// `slot_name`, with the policies given, its certificate written (named
/// `name`, no chain yet); a slot holding a key kept unless `force`.
/// Its public key, for `ca sign`.
pub fn new_key(
    serial: Option<u32>,
    slot_name: &str,
    pins: &str,
    touches: &str,
    name: &str,
    force: bool,
    pin_text: &str,
) -> Result<crate::identity::PublicKey, String> {
    let slot = slot(slot_name)?;
    let (pins, touches) = (pin_policy(pins)?, touch_policy(touches)?);
    let mut yubikey = open(serial)?;
    if !force && holds(&mut yubikey, slot) {
        return Err(format!(
            "{slot_name} holds a key already: --force puts a new one in its place (the old one gone for good)"
        ));
    }
    // The PIN before anything is taken away: a wrong one leaves the key
    // there was.
    pin(&mut yubikey, pin_text)?;
    manage(&mut yubikey)?;
    // The old key's certificate goes first: a new key whose own is not
    // written (no touch) never sits under the old one's name and chain.
    if Certificate::read(&mut yubikey, slot).is_ok() {
        Certificate::delete(&mut yubikey, slot)
            .map_err(|err| format!("the old certificate in {slot_name}: {err}"))?;
    }
    let public = yubikey::piv::generate(&mut yubikey, slot, AlgorithmId::EccP256, pins, touches)
        .map_err(|err| format!("making the key: {err}"))?;
    let point = public.subject_public_key.raw_bytes().to_vec();
    pin(&mut yubikey, pin_text)?;
    certify(&mut yubikey, slot, &public, name, None).map_err(|err| {
        format!(
            "{err}; {slot_name} holds the new key, without a certificate: imux mesh key new --yubikey --slot {slot_name} --force again"
        )
    })?;
    crate::token::public_of_point(&point)
}

/// `imux mesh key chain put`: `chain` kept in `slot_name`'s certificate,
/// rewritten (its key's, signed by it). The chain must be that key's.
pub fn put_chain(
    serial: Option<u32>,
    slot_name: &str,
    chain: &str,
    pin_text: &str,
) -> Result<String, String> {
    let slot = slot(slot_name)?;
    let mut yubikey = open(serial)?;
    let held = Certificate::read(&mut yubikey, slot).map_err(|_| {
        format!("{slot_name} has no certificate: make its key with imux mesh key new --yubikey")
    })?;
    let public = held
        .cert
        .tbs_certificate()
        .subject_public_key_info()
        .clone();
    let point = public.subject_public_key.raw_bytes().to_vec();
    let key = crate::token::public_of_point(&point)?;
    let certs = crate::cert::chain_from_text(chain)?;
    let first = certs.first().ok_or("an empty chain")?.body()?;
    if first.key != key.encode_protobuf() {
        return Err(format!("the chain is not the key's in {slot_name}"));
    }
    manage(&mut yubikey)?;
    pin(&mut yubikey, pin_text)?;
    certify(&mut yubikey, slot, &public, &first.name, Some(chain))?;
    Ok(format!("{}'s chain kept in {slot_name}", first.name))
}

/// `imux mesh key slots`: what each slot of the `YubiKey` holds.
pub fn slots(serial: Option<u32>) -> Result<Value, String> {
    let mut yubikey = open(serial)?;
    let mut shown = Vec::new();
    for name in SLOTS {
        let slot = slot(name)?;
        let held = Certificate::read(&mut yubikey, slot).ok();
        let made_here = yubikey::piv::attest(&mut yubikey, slot).is_ok();
        let mut entry = json!({ "slot": name, "key": held.is_some() || made_here });
        if made_here {
            entry["made_on_the_yubikey"] = true.into();
        }
        if let Some(held) = held {
            let der = held.cert.to_der().map_err(|err| err.to_string())?;
            entry["subject"] = slotcert::subject_of(&der)?.into();
            match slotcert::chain_of(&der)? {
                None => entry["imux"] = false.into(),
                Some(None) => entry["chain"] = Value::Null,
                Some(Some(chain)) => {
                    let names = crate::cert::chain_from_text(&chain)?
                        .iter()
                        .map(|cert| cert.body().map(|body| body.name))
                        .collect::<Result<Vec<String>, String>>()?;
                    entry["chain"] = names.into();
                }
            }
        }
        shown.push(entry);
    }
    Ok(
        json!({ "serial": yubikey.serial().0, "version": yubikey.version().to_string(), "slots": shown }),
    )
}
