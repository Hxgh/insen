//! Offline update verification. Hosts may use only the metadata or file API.
#![allow(dead_code)]

use base64::Engine as _;
use minisign_verify::{PublicKey as MinisignPublicKey, Signature as MinisignSignature};
use sha2::{Digest, Sha256};
use std::{fs::File, io::Read, path::Path};

pub const MAX_SIGNATURE_BYTES: usize = 4 * 1024;

pub fn decode_minisign_pubkey(raw: &str) -> Result<MinisignPublicKey, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Minisign public key cannot be empty".to_owned());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(trimmed)
        .map_err(|e| format!("Invalid base64 Minisign public key: {e}"))?;
    let text = std::str::from_utf8(&bytes)
        .map_err(|e| format!("Invalid UTF-8 Minisign public key: {e}"))?;
    MinisignPublicKey::decode(text).map_err(|e| format!("Invalid Minisign public key: {e}"))
}

pub fn decode_minisign_signature(raw: &str) -> Result<MinisignSignature, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Minisign signature cannot be empty".to_owned());
    }
    if trimmed.len() > MAX_SIGNATURE_BYTES {
        return Err("Minisign signature exceeds maximum allowed size".to_owned());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(trimmed)
        .map_err(|e| format!("Invalid base64 Minisign signature: {e}"))?;
    let text = std::str::from_utf8(&bytes)
        .map_err(|e| format!("Invalid UTF-8 Minisign signature: {e}"))?;
    MinisignSignature::decode(text).map_err(|e| format!("Invalid Minisign signature: {e}"))
}

pub fn normalize_version_label(raw: &str) -> &str {
    let trimmed = raw.trim();
    trimmed.strip_prefix(['v', 'V']).unwrap_or(trimmed)
}

pub fn validate_trusted_comment(
    comment: &str,
    expected_version: &str,
    expected_asset_name: &str,
) -> Result<(), String> {
    let mut file_val: Option<&str> = None;
    let mut version_val: Option<&str> = None;
    for part in comment.split('\t') {
        if let Some(v) = part.strip_prefix("file:") {
            if file_val.replace(v).is_some() {
                return Err("Duplicate file field in signature trusted comment".to_owned());
            }
        } else if part
            .strip_prefix("version:")
            .is_some_and(|v| version_val.replace(v).is_some())
        {
            return Err("Duplicate version field in signature trusted comment".to_owned());
        }
    }
    let Some(signed_file) = file_val.filter(|s| !s.is_empty()) else {
        return Err("Signature trusted comment is missing file binding".to_owned());
    };
    if signed_file != expected_asset_name {
        return Err(format!(
            "Signature file mismatch: expected {expected_asset_name}, got {signed_file}"
        ));
    }
    let Some(signed_ver) = version_val.filter(|s| !s.is_empty()) else {
        return Err("Signature trusted comment is missing version binding".to_owned());
    };
    let norm_signed = normalize_version_label(signed_ver);
    let norm_expected = normalize_version_label(expected_version);
    if norm_signed != norm_expected {
        return Err(format!(
            "Signature version mismatch: expected {norm_expected}, got {norm_signed}"
        ));
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VerifyMetaErr {
    MissingSignature(String),
    InvalidSignature(String),
}

pub fn verify_signature_metadata(
    pubkey: Option<&MinisignPublicKey>,
    sig_raw: Option<&str>,
    expected_version: &str,
    expected_asset_name: &str,
) -> Result<(), VerifyMetaErr> {
    let Some(pk) = pubkey else {
        return Ok(());
    };
    let Some(raw) = sig_raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Err(VerifyMetaErr::MissingSignature(
            "Update metadata is missing required Minisign signature".to_owned(),
        ));
    };
    let sig = decode_minisign_signature(raw).map_err(VerifyMetaErr::InvalidSignature)?;
    pk.verify_stream(&sig)
        .map_err(|e| VerifyMetaErr::InvalidSignature(format!("Update signature rejected: {e}")))?;
    validate_trusted_comment(sig.trusted_comment(), expected_version, expected_asset_name)
        .map_err(VerifyMetaErr::InvalidSignature)?;
    Ok(())
}

pub struct VerifySpec<'a> {
    pub expected_sha256: &'a str,
    pub expected_size: Option<u64>,
    pub pubkey: Option<&'a MinisignPublicKey>,
    pub signature: Option<&'a str>,
    pub expected_version: &'a str,
    pub expected_asset_name: &'a str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VerifyErr {
    Io(String),
    Invalid(String),
}

impl VerifyErr {
    pub fn into_message(self) -> String {
        match self {
            Self::Io(m) | Self::Invalid(m) => m,
        }
    }
}

pub fn verify_file_sync(path: &Path, spec: VerifySpec<'_>) -> Result<u64, VerifyErr> {
    let decoded_sig = if spec.pubkey.is_some() {
        let Some(raw) = spec.signature.map(str::trim).filter(|s| !s.is_empty()) else {
            return Err(VerifyErr::Invalid(
                "Update is missing required Minisign signature".to_owned(),
            ));
        };
        Some(decode_minisign_signature(raw).map_err(VerifyErr::Invalid)?)
    } else {
        None
    };

    let mut stream_verifier = match (spec.pubkey, decoded_sig.as_ref()) {
        (Some(pk), Some(sig)) => Some(
            pk.verify_stream(sig)
                .map_err(|e| VerifyErr::Invalid(format!("Update signature rejected: {e}")))?,
        ),
        _ => None,
    };

    let mut file = File::open(path)
        .map_err(|e| VerifyErr::Io(format!("Failed opening {}: {e}", path.display())))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| VerifyErr::Io(format!("Failed reading {}: {e}", path.display())))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        if let Some(ref mut verifier) = stream_verifier {
            verifier.update(&buf[..n]);
        }
        total = total.saturating_add(n as u64);
    }

    if total == 0 {
        return Err(VerifyErr::Invalid("Update artifact is empty".to_owned()));
    }
    if let Some(expected_sz) = spec.expected_size.filter(|&n| n != total) {
        return Err(VerifyErr::Invalid(format!(
            "Update artifact size mismatch: expected {expected_sz}, got {total}"
        )));
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    if !hex.eq_ignore_ascii_case(spec.expected_sha256.trim()) {
        return Err(VerifyErr::Invalid(
            "Update artifact failed SHA-256 verification".to_owned(),
        ));
    }
    if let (Some(mut verifier), Some(sig)) = (stream_verifier, decoded_sig.as_ref()) {
        verifier.finalize().map_err(|e| {
            VerifyErr::Invalid(format!(
                "Update artifact signature verification failed: {e}"
            ))
        })?;
        validate_trusted_comment(
            sig.trusted_comment(),
            spec.expected_version,
            spec.expected_asset_name,
        )
        .map_err(VerifyErr::Invalid)?;
    }
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_MINISIGN_PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDRBNEEwRjhENzVBMkY3MjUKUldRbDk2SjFqUTlLU3BmRkplNHpqT2VxM094b3Q2WVQ4VS9pRitKK3VTQ09VRzNDNUhSZ2lnbW4K";
    const SIGNATURE: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVRbDk2SjFqUTlLU2w0L3RTcW1oYWZnWnRlV1V6c2xkN1JncGh6eUFGMS85YzRkcVdvMzRwbGFITm05VUxJVzgzUzlwK2U3aTlYT0Iwb3E1QmVRZjRwNmZ4UU10T2g1T3dvPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk4MTk2NTA1CWZpbGU6VGF1cmlLaXRfMC4yLjBfYWFyY2g2NC5hcHAudGFyLmd6CXZlcnNpb246MC4yLjAKTlh5UGlGNkpRSzNMQXZtZHZmdUNJM05LdkxPUlRnZit5bUJ5VnFEYm8yWXVBeGRpWkMrRFljMmY0KzIxbUFRNHlJMnluMWlDQlROZDFMYndvbDlnQ2c9PQo=";
    const ASSET: &str = "TauriKit_0.2.0_aarch64.app.tar.gz";

    #[test]
    fn public_key_and_metadata() {
        for invalid in ["", "  ", "!", "YWJj"] {
            assert!(decode_minisign_pubkey(invalid).is_err());
        }
        let key = decode_minisign_pubkey(TEST_MINISIGN_PUBKEY).unwrap();
        let check = |sig| verify_signature_metadata(Some(&key), sig, "v0.2.0", ASSET);
        assert_eq!(check(Some(SIGNATURE)), Ok(()));
        assert!(matches!(
            check(Some(" ")),
            Err(VerifyMetaErr::MissingSignature(_))
        ));
        assert!(matches!(
            check(Some("!")),
            Err(VerifyMetaErr::InvalidSignature(_))
        ));
    }

    #[test]
    fn trusted_comment_requires_unique_matching_bindings() {
        let check = |s| validate_trusted_comment(s, "v1", "app");
        assert_eq!(check("file:app\tversion:V1"), Ok(()));
        for invalid in [
            "file:app\tversion:1\tfile:app",
            "file:app\tversion:1\tversion:1",
            "file:app",
            "version:1",
            "file:app\tversion:2",
            "file:other\tversion:1",
        ] {
            assert!(check(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn signed_file_requires_matching_content_size_and_signature() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!("kit-verify-{}-{nonce}", std::process::id()));
        let key = decode_minisign_pubkey(TEST_MINISIGN_PUBKEY).unwrap();
        let mut payload = vec![b'T'; 128 * 1024];
        std::fs::write(&path, &payload).unwrap();
        let hash = format!("{:x}", Sha256::digest(&payload));
        let mut spec = VerifySpec {
            expected_sha256: &hash,
            expected_size: Some(payload.len() as u64),
            pubkey: Some(&key),
            signature: Some(SIGNATURE),
            expected_version: "0.2.0",
            expected_asset_name: ASSET,
        };
        assert_eq!(
            verify_file_sync(&path, VerifySpec { ..spec }),
            Ok(payload.len() as u64)
        );
        let reject = |spec| verify_file_sync(&path, spec).unwrap_err().into_message();
        assert!(
            reject(VerifySpec {
                signature: None,
                ..spec
            })
            .contains("missing required")
        );
        assert!(
            reject(VerifySpec {
                expected_size: Some(1),
                ..spec
            })
            .contains("size mismatch")
        );
        payload[65536] ^= 1;
        std::fs::write(&path, &payload).unwrap();
        assert!(reject(VerifySpec { ..spec }).contains("SHA-256"));
        let changed_hash = format!("{:x}", Sha256::digest(&payload));
        spec.expected_sha256 = &changed_hash;
        assert!(reject(VerifySpec { ..spec }).contains("signature verification failed"));
        std::fs::write(&path, []).unwrap();
        assert!(reject(spec).contains("empty"));
        std::fs::remove_file(path).unwrap();
    }
}
