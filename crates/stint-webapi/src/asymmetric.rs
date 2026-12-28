// Web Crypto stores keys as PKCS#8 and SubjectPublicKeyInfo. BoringSSL
// performs key generation, signing, verification and key agreement.
use btls::{
    bn::BigNum,
    derive::Deriver,
    ec::{EcGroup, EcKey},
    ecdsa::EcdsaSig,
    hash::MessageDigest,
    nid::Nid,
    pkey::{Id, PKey},
    rsa::{Padding, Rsa},
    sign::{RsaPssSaltlen, Signer, Verifier},
};
use serde_json::Value;

pub fn run(data: &[u8], key: &[u8], extra: &[u8], spec: &str) -> Option<Vec<u8>> {
    let s: Value = serde_json::from_str(spec).ok()?;
    let op = s["op"].as_str()?;
    let name = s["name"].as_str()?;
    let (curve, width) = match s["namedCurve"].as_str() {
        Some("P-256") => (Nid::X9_62_PRIME256V1, 32),
        Some("P-384") => (Nid::SECP384R1, 48),
        Some("P-521") => (Nid::SECP521R1, 66),
        _ => (Nid::UNDEF, 0),
    };
    let id = match name {
        "ECDSA" | "ECDH" if width > 0 => Id::EC,
        "RSA-PSS" | "RSASSA-PKCS1-v1_5" => Id::RSA,
        "Ed25519" => Id::ED25519,
        "X25519" => Id::X25519,
        _ => return None,
    };
    if op == "generate" {
        let k = if id == Id::EC {
            let group = EcGroup::from_curve_name(curve).ok()?;
            PKey::from_ec_key(EcKey::generate(&group).ok()?).ok()?
        } else if id == Id::RSA {
            let bits = s["modulusLength"].as_u64()?;
            if !matches!(bits, 2048 | 3072 | 4096) {
                return None;
            }
            PKey::from_rsa(Rsa::generate(bits as u32).ok()?).ok()?
        } else {
            PKey::generate(id).ok()?
        };
        return k.private_key_to_der_pkcs8().ok();
    }
    let private = || PKey::private_key_from_pkcs8(key).ok();
    let public = || PKey::public_key_from_der(key).ok();
    if matches!(op, "public" | "validate") {
        let der = if op == "public" {
            private()?.public_key_to_der().ok()?
        } else {
            key.to_vec()
        };
        let k = PKey::public_key_from_der(&der).ok()?;
        if k.id() != id {
            return None;
        }
        if id == Id::EC && k.ec_key().ok()?.group().curve_name() != Some(curve) {
            return None;
        }
        if id == Id::RSA {
            let rsa = k.rsa().ok()?;
            if !matches!(k.bits(), 2048 | 3072 | 4096) || rsa.e().to_vec() != [1, 0, 1] {
                return None;
            }
            if op == "validate" {
                return Some(k.bits().to_be_bytes().to_vec());
            }
        }
        return Some(der);
    }
    if op == "derive" && matches!(name, "ECDH" | "X25519") {
        let k = private()?;
        let peer = PKey::public_key_from_der(extra).ok()?;
        let mut d = Deriver::new(&k).ok()?;
        d.set_peer(&peer).ok()?;
        return d.derive_to_vec().ok();
    }
    let md = || {
        Some(match s["hash"].as_str()? {
            "SHA-256" => MessageDigest::sha256(),
            "SHA-384" => MessageDigest::sha384(),
            "SHA-512" => MessageDigest::sha512(),
            _ => return None,
        })
    };
    let salt = || {
        Some(RsaPssSaltlen::custom(
            i32::try_from(s["salt"].as_u64()?).ok()?,
        ))
    };
    if op == "sign" {
        let k = private()?;
        let mut signer = if id == Id::ED25519 {
            Signer::new_without_digest(&k)
        } else {
            Signer::new(md()?, &k)
        }
        .ok()?;
        if name == "RSA-PSS" {
            signer.set_rsa_padding(Padding::PKCS1_PSS).ok()?;
            signer.set_rsa_pss_saltlen(salt()?).ok()?;
        }
        let sig = signer.sign_oneshot_to_vec(data).ok()?;
        if id != Id::EC {
            return Some(sig);
        }
        let sig = EcdsaSig::from_der(&sig).ok()?;
        return Some(
            [
                sig.r().to_vec_padded(width).ok()?,
                sig.s().to_vec_padded(width).ok()?,
            ]
            .concat(),
        );
    }
    if op != "verify" {
        return None;
    }
    let k = public()?;
    let mut v = if id == Id::ED25519 {
        Verifier::new_without_digest(&k)
    } else {
        Verifier::new(md()?, &k)
    }
    .ok()?;
    if name == "RSA-PSS" {
        v.set_rsa_padding(Padding::PKCS1_PSS).ok()?;
        v.set_rsa_pss_saltlen(salt()?).ok()?;
    }
    let der;
    let signature = if id == Id::EC {
        if extra.len() != 2 * width {
            return Some(vec![0]);
        }
        der = EcdsaSig::from_private_components(
            BigNum::from_slice(&extra[..width]).ok()?,
            BigNum::from_slice(&extra[width..]).ok()?,
        )
        .ok()?
        .to_der()
        .ok()?;
        &der[..]
    } else {
        extra
    };
    Some(vec![u8::from(
        v.verify_oneshot(signature, data).unwrap_or(false),
    )])
}
