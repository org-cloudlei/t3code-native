//! `unlockOpenDocument`: an OpenDocument file's encrypted parts, as its manifest describes
//! them: PBKDF2 over the password's SHA-1 or SHA-256, AES-CBC, then raw deflate, checked by the
//! hash of the first kilobyte.

use super::archive::Archive;
use super::xml::{decode, find, parse};
use aes::cipher::{BlockDecryptMut, KeyIvInit};
use sha2::Digest;
use std::collections::HashMap;
use std::io::Read;

/// Why a file did not open: a message, or the password it needs.
#[derive(Debug, PartialEq, Eq)]
pub enum Locked {
    Message(&'static str),
    Password { incorrect: bool },
}

impl From<&'static str> for Locked {
    fn from(message: &'static str) -> Self {
        Locked::Message(message)
    }
}

const INVALID: &str = "This file is damaged or is not a valid Office document.";
const UNSUPPORTED: &str = "This file uses encryption that the preview cannot open.";
const MANIFEST_ALGORITHM: &str = "urn:oasis:names:tc:opendocument:xmlns:manifest:1.0#";

struct Part {
    path: String,
    size: usize,
    iterations: u32,
    key_bytes: usize,
    iv: Vec<u8>,
    salt: Vec<u8>,
    expected: Vec<u8>,
    start_sha256: bool,
    checksum_sha256: bool,
}

fn base64(value: Option<&str>) -> Result<Vec<u8>, Locked> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD
        .decode(value.ok_or(Locked::Message(INVALID))?)
        .map_err(|_| Locked::Message(INVALID))
}

fn sha(sha256: bool, data: &[u8]) -> Vec<u8> {
    if sha256 {
        sha2::Sha256::digest(data).to_vec()
    } else {
        sha1::Sha1::digest(data).to_vec()
    }
}

/// The decrypted parts by path, or none when nothing is encrypted.
pub fn unlock(archive: &Archive, password: Option<&str>) -> Result<HashMap<String, Vec<u8>>, Locked> {
    let Some(entry) = archive.entries.iter().find(|e| e.path == "META-INF/manifest.xml") else {
        return Ok(HashMap::new());
    };
    let source = archive.read(entry).map_err(Locked::Message)?;
    if source.is_empty() {
        return Ok(HashMap::new());
    }
    let xml = parse(&decode(&source)).map_err(Locked::Message)?;
    let mut parts = Vec::new();
    for file in find(&xml, "manifest:file-entry", None) {
        let Some(encryption) = find(file, "manifest:encryption-data", None).first().copied() else {
            continue;
        };
        let first = |name: &str| find(encryption, name, None).first().copied();
        let (Some(key), Some(algorithm)) = (first("manifest:key-derivation"), first("manifest:algorithm")) else {
            return Err(Locked::Message(UNSUPPORTED));
        };
        let start = first("manifest:start-key-generation");
        let cipher = algorithm.attr("manifest:algorithm-name").unwrap_or("");
        let key_bytes = match cipher {
            "http://www.w3.org/2001/04/xmlenc#aes128-cbc" => 16,
            "http://www.w3.org/2001/04/xmlenc#aes192-cbc" => 24,
            "http://www.w3.org/2001/04/xmlenc#aes256-cbc" => 32,
            _ => return Err(Locked::Message(UNSUPPORTED)),
        };
        let derivation = key.attr("manifest:key-derivation-name").unwrap_or("");
        let start_name = start.and_then(|s| s.attr("manifest:start-key-generation-name"));
        let check = encryption.attr("manifest:checksum-type").unwrap_or("");
        let derivation_ok = derivation == "PBKDF2" || derivation == format!("{MANIFEST_ALGORITHM}pbkdf2");
        let start_ok = start_name.is_none_or(|name| {
            matches!(
                name,
                "SHA1"
                    | "http://www.w3.org/2000/09/xmldsig#sha1"
                    | "http://www.w3.org/2000/09/xmldsig#sha256"
                    | "http://www.w3.org/2001/04/xmlenc#sha256"
            )
        });
        let check_ok = check == "SHA1/1K"
            || check == format!("{MANIFEST_ALGORITHM}sha1-1k")
            || check == format!("{MANIFEST_ALGORITHM}sha256-1k");
        if !derivation_ok || !start_ok || !check_ok {
            return Err(Locked::Message(UNSUPPORTED));
        }
        let iterations = key
            .attr("manifest:iteration-count")
            .and_then(|n| n.parse::<u32>().ok())
            .filter(|n| *n >= 1)
            .ok_or(Locked::Message(INVALID))?;
        let path = file.attr("manifest:full-path").ok_or(Locked::Message(INVALID))?.to_owned();
        let size = file
            .attr("manifest:size")
            .and_then(|n| n.parse::<usize>().ok())
            .ok_or(Locked::Message(INVALID))?;
        parts.push(Part {
            path,
            size,
            iterations,
            key_bytes,
            iv: base64(algorithm.attr("manifest:initialisation-vector"))?,
            salt: base64(key.attr("manifest:salt"))?,
            expected: base64(encryption.attr("manifest:checksum"))?,
            start_sha256: start_name.is_some_and(|n| n.ends_with("sha256")),
            checksum_sha256: check.ends_with("sha256-1k"),
        });
    }
    if parts.is_empty() {
        return Ok(HashMap::new());
    }
    if parts.iter().any(|p| p.path == "encrypted-package") {
        return Err(Locked::Message(UNSUPPORTED));
    }
    let password = password.ok_or(Locked::Password { incorrect: false })?;
    let rounds: u64 = parts
        .iter()
        .map(|p| u64::from(p.iterations) * p.key_bytes.div_ceil(20) as u64)
        .sum();
    if rounds > 4_000_000 || parts.iter().any(|p| p.iterations > 1_000_000) {
        return Err(Locked::Message("This document requires too much work to decrypt in the preview."));
    }
    let total: usize = parts.iter().map(|p| p.size).sum();
    if total > 50 * 1024 * 1024
        || parts.iter().any(|p| p.path.to_ascii_lowercase().ends_with(".xml") && p.size > 8 * 1024 * 1024)
    {
        return Err(Locked::Message("The expanded document is too large to preview safely."));
    }
    let mut out = HashMap::new();
    for part in parts {
        let entry = archive
            .entries
            .iter()
            .find(|e| e.path == part.path)
            .ok_or(Locked::Message(INVALID))?;
        let encrypted = archive.read(entry).map_err(Locked::Message)?;
        if encrypted.is_empty() || !encrypted.len().is_multiple_of(16) || part.iv.len() != 16 || part.salt.len() > 64 {
            return Err(Locked::Message(INVALID));
        }
        let mut key = vec![0u8; part.key_bytes];
        pbkdf2::pbkdf2_hmac::<sha1::Sha1>(&sha(part.start_sha256, password.as_bytes()), &part.salt, part.iterations, &mut key);
        let mut plain = encrypted;
        macro_rules! run {
            ($cipher:ty) => {{
                let mut decryptor = cbc::Decryptor::<$cipher>::new_from_slices(&key, &part.iv)
                    .map_err(|_| Locked::Message(INVALID))?;
                for block in plain.chunks_exact_mut(16) {
                    decryptor.decrypt_block_mut(block.into());
                }
            }};
        }
        match part.key_bytes {
            16 => run!(aes::Aes128),
            24 => run!(aes::Aes192),
            _ => run!(aes::Aes256),
        }
        let padding = usize::from(plain.last().copied().unwrap_or(0));
        let incorrect = Locked::Password { incorrect: true };
        if !(1..=16).contains(&padding) {
            return Err(incorrect);
        }
        plain.truncate(plain.len() - padding);
        if sha(part.checksum_sha256, &plain[..plain.len().min(1024)]) != part.expected {
            return Err(incorrect);
        }
        let mut inflated = Vec::with_capacity(part.size);
        flate2::read::DeflateDecoder::new(plain.as_slice())
            .take(part.size as u64 + 1)
            .read_to_end(&mut inflated)
            .map_err(|_| Locked::Message(INVALID))?;
        if inflated.len() != part.size {
            return Err(Locked::Message(INVALID));
        }
        out.insert(part.path, inflated);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::{Locked, unlock};
    use crate::ui::right_panel::preview::archive::Archive;
    use crate::ui::right_panel::preview::odf::{Kind, Opened, open};

    const LOCKED: &[u8] = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../web/test/fixtures/file-passwords/locked.odt"
    ));

    #[test]
    fn locked_writer_files_open_with_their_password() {
        let archive = Archive::open("locked.zip", LOCKED.to_vec(), None).unwrap();
        assert_eq!(unlock(&archive, None).unwrap_err(), Locked::Password { incorrect: false });
        assert_eq!(unlock(&archive, Some("wrong")).unwrap_err(), Locked::Password { incorrect: true });
        let parts = unlock(&archive, Some("open me")).unwrap();
        let Ok(Opened::Pages(pages)) = open(&archive, Kind::Text, &parts) else { panic!() };
        assert!(pages[0].1.text().contains("Unlocked Writer"));
    }
}
