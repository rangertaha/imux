//! A chain kept on a `YubiKey`, in a PIV slot's certificate.
//!
//! A slot's certificate object holds X.509, as `ykman`, OpenSSL and every
//! PIV tool expect; imux's certificates are its own. So the slot holds a
//! minimal X.509 certificate of the slot's key, self-signed by it, its
//! Netscape Comment extension (2.16.840.1.113730.1.13, an `IA5String` every
//! tool shows as text) carrying the chain: [`MARK`], then the chain's
//! lines (`imux mesh ca sign`'s). A key imux made with no chain yet holds
//! the mark alone.
//!
//! Reading needs no PIN and no touch: a slot's certificate is public, as
//! the chain in it is.

use der::Decode as _;
use der::asn1::Ia5String;
use x509_cert::Certificate;

/// The Netscape Comment extension's OID.
pub const COMMENT: der::oid::ObjectIdentifier =
    der::oid::ObjectIdentifier::new_unwrap("2.16.840.1.113730.1.13");

/// How the comment of a certificate imux wrote begins.
pub const MARK: &str = "imux-chain-1";

/// The comment for `chain` (none: a key with no chain yet).
#[must_use]
pub fn comment(chain: Option<&str>) -> String {
    match chain.map(str::trim).filter(|chain| !chain.is_empty()) {
        Some(chain) => format!("{MARK}\n{chain}"),
        None => MARK.to_owned(),
    }
}

/// What a slot's certificate `der` says: `None` when imux did not write
/// it (no comment of its own), `Some(None)` a key of imux's with no chain
/// yet, `Some(Some(chain))` its chain's lines.
pub fn chain_of(der: &[u8]) -> Result<Option<Option<String>>, String> {
    let cert =
        Certificate::from_der(der).map_err(|err| format!("the slot's certificate: {err}"))?;
    let Some(extensions) = cert.tbs_certificate().extensions() else {
        return Ok(None);
    };
    let Some(found) = extensions.iter().find(|ext| ext.extn_id == COMMENT) else {
        return Ok(None);
    };
    let text = Ia5String::from_der(found.extn_value.as_bytes())
        .map_err(|err| format!("the slot's certificate's comment: {err}"))?;
    let text = text.to_string();
    let Some(rest) = text.strip_prefix(MARK) else {
        return Ok(None);
    };
    let chain = rest.trim();
    Ok(Some((!chain.is_empty()).then(|| chain.to_owned())))
}

/// The Netscape Comment extension, carrying its text: what a slot's
/// certificate is written with.
pub struct Comment(pub String);

impl x509_cert::ext::ToExtension for Comment {
    type Error = der::Error;

    fn to_extension(
        self,
        _: &x509_cert::name::Name,
        _: &[x509_cert::ext::Extension],
    ) -> Result<x509_cert::ext::Extension, Self::Error> {
        use der::Encode as _;
        let text = Ia5String::new(&self.0)?;
        Ok(x509_cert::ext::Extension {
            extn_id: COMMENT,
            critical: false,
            extn_value: der::asn1::OctetString::new(text.to_der()?)?,
        })
    }
}

/// The subject's common name of certificate `der`, as text.
pub fn subject_of(der: &[u8]) -> Result<String, String> {
    let cert =
        Certificate::from_der(der).map_err(|err| format!("the slot's certificate: {err}"))?;
    Ok(cert.tbs_certificate().subject().to_string())
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "tests")]
mod tests {
    use super::*;

    /// A certificate as a slot holds one: `key`'s, self-signed, carrying
    /// `comment`.
    fn certificate(comment: Option<&str>) -> Vec<u8> {
        use der::Encode as _;
        use std::str::FromStr as _;
        use x509_cert::builder::{Builder as _, CertificateBuilder, profile::BuilderProfile};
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

        let key = p256::ecdsa::SigningKey::from_slice(&[7; 32]).unwrap();
        let public = x509_cert::spki::SubjectPublicKeyInfoOwned::from_der(
            key.verifying_key().to_public_key_der().unwrap().as_bytes(),
        )
        .unwrap();
        let name = x509_cert::name::Name::from_str("CN=imux 9a").unwrap();
        let mut builder = CertificateBuilder::new(
            Own(name),
            x509_cert::serial_number::SerialNumber::new(&[1]).unwrap(),
            x509_cert::time::Validity::from_now(std::time::Duration::from_secs(3600)).unwrap(),
            public,
        )
        .unwrap();
        if let Some(comment) = comment {
            builder.add_extension(Comment(comment.to_owned())).unwrap();
        }
        builder
            .build::<_, p256::ecdsa::DerSignature>(&key)
            .unwrap()
            .to_der()
            .unwrap()
    }

    #[test]
    fn a_slots_certificate_gives_back_the_chain_imux_put_in_it() {
        let held = certificate(Some(&comment(Some("AAAA\nBBBB"))));
        assert_eq!(
            chain_of(&held).unwrap(),
            Some(Some("AAAA\nBBBB".to_owned()))
        );
        assert_eq!(subject_of(&held).unwrap(), "CN=imux 9a");
        // A key imux made, no chain yet; and a certificate not imux's.
        assert_eq!(
            chain_of(&certificate(Some(&comment(None)))).unwrap(),
            Some(None)
        );
        assert_eq!(
            chain_of(&certificate(Some("someone else's"))).unwrap(),
            None
        );
        assert_eq!(chain_of(&certificate(None)).unwrap(), None);
        assert!(chain_of(b"not DER").is_err());
    }

    #[test]
    fn a_comment_carries_the_chain_or_says_none_yet() {
        assert_eq!(comment(None), MARK);
        assert_eq!(comment(Some("  ")), MARK);
        assert_eq!(comment(Some("AAA\nBBB\n")), format!("{MARK}\nAAA\nBBB"));
    }
}
