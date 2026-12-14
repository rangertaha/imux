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

#[test]
fn a_ca_on_a_token_signs_what_checks_out() {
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
