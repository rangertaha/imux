//! A CA whose key is on a token, over PKCS#11 (`docs/pki.md`, step 4):
//! it signs nodes' certificates and a revocation list, and they check
//! out up to the root. Runs where a token is given: `IMUX_TEST_PKCS11`
//! (the module, `SoftHSM`'s in CI), `IMUX_TEST_PKCS11_PIN`, and a P-256 key
//! with ID 02 on it (as `libykcs11` gives PIV slot 9c).
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]
#![expect(clippy::unwrap_used, reason = "tests")]

use imux_mesh::cert::{self, Cert, Kind, Signer as _};
use imux_mesh::token::Token;
use libp2p::identity::Keypair;

/// One test at a time on the token: a PKCS#11 library is the process's,
/// and the first test done finalizes it under the other.
static TOKEN: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// A slot's certificate as `imux mesh key chain put` writes one: of the
/// key whose SEC1 point is `point`, carrying `chain` (signed here by a
/// software key: nothing reads its signature).
fn slot_certificate(point: &[u8], chain: &str) -> Vec<u8> {
    use std::str::FromStr as _;
    use x509_cert::builder::{Builder as _, CertificateBuilder, profile::BuilderProfile};
    use x509_cert::der::{Decode as _, Encode as _};
    use x509_cert::spki::EncodePublicKey as _;

    struct Own(x509_cert::name::Name);
    impl BuilderProfile for Own {
        fn get_issuer(&self, _: &x509_cert::name::Name) -> x509_cert::name::Name {
            self.0.clone()
        }
        fn get_subject(&self) -> x509_cert::name::Name {
            self.0.clone()
        }
        fn build_extensions(
            &self,
            _: x509_cert::spki::SubjectPublicKeyInfoRef<'_>,
            _: x509_cert::spki::SubjectPublicKeyInfoRef<'_>,
            _: &x509_cert::TbsCertificate,
        ) -> x509_cert::builder::Result<Vec<x509_cert::ext::Extension>> {
            Ok(Vec::new())
        }
    }
    let public = p256::PublicKey::from_sec1_bytes(point).unwrap();
    let spki = x509_cert::spki::SubjectPublicKeyInfoOwned::from_der(
        public.to_public_key_der().unwrap().as_bytes(),
    )
    .unwrap();
    let mut builder = CertificateBuilder::new(
        Own(x509_cert::name::Name::from_str("CN=imux alice").unwrap()),
        x509_cert::serial_number::SerialNumber::new(&[1]).unwrap(),
        x509_cert::time::Validity::from_now(std::time::Duration::from_secs(3600)).unwrap(),
        spki,
    )
    .unwrap();
    builder
        .add_extension(imux_mesh::slotcert::Comment(imux_mesh::slotcert::comment(
            Some(chain),
        )))
        .unwrap();
    let signer = p256::ecdsa::SigningKey::from_slice(&[9; 32]).unwrap();
    builder
        .build::<_, p256::ecdsa::DerSignature>(&signer)
        .unwrap()
        .to_der()
        .unwrap()
}

/// `der` written on the token as the certificate of the key with ID `id`.
fn put_certificate(module: &str, pin: &str, id: u8, der: &[u8]) {
    use cryptoki::context::{CInitializeArgs, CInitializeFlags, Pkcs11};
    use cryptoki::object::{Attribute, CertificateType, ObjectClass};
    use cryptoki::session::UserType;
    use cryptoki::types::AuthPin;

    let context = Pkcs11::new(module).unwrap();
    let _ = context.initialize(CInitializeArgs::new(CInitializeFlags::OS_LOCKING_OK));
    let slot = context.get_slots_with_token().unwrap()[0];
    let session = context.open_rw_session(slot).unwrap();
    session
        .login(UserType::User, Some(&AuthPin::from(pin.to_owned())))
        .unwrap();
    for old in session
        .find_objects(&[
            Attribute::Class(ObjectClass::CERTIFICATE),
            Attribute::Id(vec![id]),
        ])
        .unwrap()
    {
        session.destroy_object(old).unwrap();
    }
    session
        .create_object(&[
            Attribute::Class(ObjectClass::CERTIFICATE),
            Attribute::CertificateType(CertificateType::X_509),
            Attribute::Token(true),
            Attribute::Id(vec![id]),
            Attribute::Value(der.to_vec()),
            Attribute::Subject(Vec::new()),
        ])
        .unwrap();
}

#[test]
fn a_persons_chain_kept_on_the_token_is_read_back_for_login() {
    let _turn = TOKEN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Ok(module) = std::env::var("IMUX_TEST_PKCS11") else {
        eprintln!("no IMUX_TEST_PKCS11: no token to test with");
        return;
    };
    let pin = std::env::var("IMUX_TEST_PKCS11_PIN").unwrap_or_else(|_| "123456".to_owned());
    // Alice's key is the token's in 9c (ID 02); a CA of files signs it.
    let token = Token::open(module.as_ref(), "9c", None).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let root = Keypair::generate_ecdsa();
    let ca = Keypair::generate_ecdsa();
    let ca_cert = Cert::sign(
        &cert::body(Kind::Ca, "fleet", &ca.public(), "admin", now, 365),
        &root,
    )
    .unwrap();
    let user = Cert::sign(
        &cert::body(Kind::User, "alice", &token.public(), "admin", now, 30),
        &ca,
    )
    .unwrap();
    let chain = format!("{}\n{}", user.to_text(), ca_cert.to_text());
    put_certificate(&module, &pin, 2, &slot_certificate(token.point(), &chain));
    drop(token);

    assert_eq!(
        imux_mesh::token::chain_in(module.as_ref(), "9c").unwrap(),
        chain
    );
    // No certificate in 9a (ID 01): said so.
    assert!(imux_mesh::token::chain_in(module.as_ref(), "9a").is_err());

    // imux mesh login with no --user-chain: the token's, its session
    // chain signed by the token's key.
    let dir = std::env::temp_dir().join(format!("imux-token-login-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join("session.chain");
    let said = std::process::Command::new(env!("CARGO_BIN_EXE_imux-mesh"))
        .args([
            "login", "--pkcs11", &module, "--slot", "9c", "--hours", "1", "--out",
        ])
        .arg(&out)
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .env("IMUX_PKCS11_PIN", &pin)
        .env_remove("IMUX_SESSION")
        .output()
        .unwrap();
    assert!(said.status.success(), "{said:?}");
    let written = cert::chain_from_text(&std::fs::read_to_string(&out).unwrap()).unwrap();
    assert_eq!(written.len(), 3, "session, alice, the CA");
    assert_eq!(
        written[0].body().unwrap().name.split('@').next(),
        Some("alice")
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_ca_on_a_token_signs_what_checks_out() {
    let _turn = TOKEN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Ok(module) = std::env::var("IMUX_TEST_PKCS11") else {
        eprintln!("no IMUX_TEST_PKCS11: no token to test with");
        return;
    };
    let pin = std::env::var("IMUX_TEST_PKCS11_PIN").unwrap_or_else(|_| "123456".to_owned());
    let token = Token::open(module.as_ref(), "9c", Some(&pin)).unwrap();
    let now = 1_800_000_000;
    let root = Keypair::generate_ecdsa();
    let ca_cert = Cert::sign(
        &cert::body(Kind::Ca, "fleet", &token.public(), "admin", now, 365),
        &root,
    )
    .unwrap();
    let node = Keypair::generate_ed25519();
    let node_cert = Cert::sign(
        &cert::body(Kind::Node, "web1", &node.public(), "viewer", now, 90),
        &token,
    )
    .unwrap();
    let chain = [node_cert, ca_cert.clone()];
    let grant = cert::check(
        &chain,
        &root.public(),
        &node.public().to_peer_id(),
        now,
        &|_, _| false,
    )
    .unwrap();
    assert_eq!(grant.name, "web1");

    let list = cert::RevocationList {
        issued: now,
        serials: vec![chain[0].body().unwrap().serial],
        keys: Vec::new(),
    };
    let text = cert::sign_revocations(&list, &token, &ca_cert).unwrap();
    let revocations = cert::check_revocations(&text, &root.public(), now).unwrap();
    assert!(
        cert::check(
            &chain,
            &root.public(),
            &node.public().to_peer_id(),
            now,
            &|serial, key| revocations.revokes(serial, key)
        )
        .is_err()
    );
    // A wrong PIN is refused.
    assert!(Token::open(module.as_ref(), "9c", Some("000000")).is_err());
}
