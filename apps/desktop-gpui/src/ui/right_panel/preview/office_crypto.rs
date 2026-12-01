//! Password-protected Word, PowerPoint and Excel files (`officeEncryption`,
//! `officeEncryptedStreams`): the package sits encrypted in an MS-CFB container, as agile
//! (AES with SHA-1 to SHA-512) or standard (AES-ECB with SHA-1) encryption.

use aes::cipher::{BlockDecrypt, BlockDecryptMut, KeyInit, KeyIvInit};
use hmac::Mac;
use sha2::Digest;

const END_OF_CHAIN: u32 = 0xffff_fffe;
const MAX_DIRECTORY: usize = 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    Invalid,
    NotOpenXml,
    Unsupported,
    PasswordRequired,
    WrongPassword,
}

impl Failure {
    pub fn message(&self) -> &'static str {
        match self {
            Failure::Invalid => "This file is damaged or is not a valid Office document.",
            Failure::NotOpenXml => "This is not a valid Office Open XML file.",
            Failure::Unsupported => "This file uses encryption that the preview cannot open.",
            Failure::PasswordRequired => "This file requires a password.",
            Failure::WrongPassword => "Incorrect password. Try again.",
        }
    }
}

type Result<T> = std::result::Result<T, Failure>;

/// `isCompoundOfficeFile`.
pub fn is_compound(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1])
}

fn u16_at(bytes: &[u8], at: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(bytes.get(at..at + 2).ok_or(Failure::Invalid)?.try_into().map_err(|_| Failure::Invalid)?))
}

fn u32_at(bytes: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(bytes.get(at..at + 4).ok_or(Failure::Invalid)?.try_into().map_err(|_| Failure::Invalid)?))
}

fn u64_at(bytes: &[u8], at: usize) -> Result<u64> {
    Ok(u64::from_le_bytes(bytes.get(at..at + 8).ok_or(Failure::Invalid)?.try_into().map_err(|_| Failure::Invalid)?))
}

struct Container<'a> {
    bytes: &'a [u8],
    sector: usize,
    sectors: usize,
    fat: Vec<u32>,
    used: std::collections::HashSet<u32>,
}

impl<'a> Container<'a> {
    fn sector(&self, id: u32) -> Result<&'a [u8]> {
        let id = id as usize;
        if id >= self.sectors {
            return Err(Failure::Invalid);
        }
        let start = (id + 1) * self.sector;
        self.bytes.get(start..start + self.sector).ok_or(Failure::Invalid)
    }

    fn reserve(&mut self, id: u32) -> Result<&'a [u8]> {
        if !self.used.insert(id) {
            return Err(Failure::Invalid);
        }
        self.sector(id)
    }

    fn chain(&mut self, start: u32, max: usize, size: Option<usize>) -> Result<Vec<u8>> {
        let mut data = Vec::new();
        let mut id = start;
        let limit = max.div_ceil(self.sector);
        let mut count = 0;
        while id != END_OF_CHAIN {
            if count >= limit {
                return Err(Failure::Invalid);
            }
            data.extend_from_slice(self.reserve(id)?);
            count += 1;
            id = *self.fat.get(id as usize).ok_or(Failure::Invalid)?;
        }
        if let Some(size) = size {
            if count != size.div_ceil(self.sector) {
                return Err(Failure::Invalid);
            }
            data.truncate(size);
        }
        Ok(data)
    }
}

/// `readOfficeEncryptedStreams`: `EncryptionInfo` and `EncryptedPackage`.
pub fn streams(bytes: &[u8]) -> Result<(Vec<u8>, Vec<u8>)> {
    if bytes.len() < 512 {
        return Err(Failure::Invalid);
    }
    let version = u16_at(bytes, 26)?;
    let shift = u16_at(bytes, 30)?;
    if u16_at(bytes, 28)? != 0xfffe
        || u16_at(bytes, 32)? != 6
        || u32_at(bytes, 56)? != 4096
        || !((version == 3 && shift == 9) || (version == 4 && shift == 12))
    {
        return Err(Failure::Invalid);
    }
    let sector = 1usize << shift;
    if !bytes.len().is_multiple_of(sector) || bytes.len() / sector < 2 {
        return Err(Failure::Invalid);
    }
    let sectors = bytes.len() / sector - 1;
    let fat_count = u32_at(bytes, 44)? as usize;
    let difat_count = u32_at(bytes, 72)? as usize;
    if fat_count > sectors || difat_count > sectors {
        return Err(Failure::Invalid);
    }
    let mut container = Container {
        bytes,
        sector,
        sectors,
        fat: Vec::new(),
        used: Default::default(),
    };
    let mut fat_sectors = Vec::new();
    for index in 0..fat_count.min(109) {
        fat_sectors.push(u32_at(bytes, 76 + index * 4)?);
    }
    let mut difat = u32_at(bytes, 68)?;
    for _ in 0..difat_count {
        let table = container.reserve(difat)?;
        let mut offset = 0;
        while offset < sector - 4 && fat_sectors.len() < fat_count {
            fat_sectors.push(u32_at(table, offset)?);
            offset += 4;
        }
        difat = u32_at(table, sector - 4)?;
    }
    if fat_sectors.len() != fat_count {
        return Err(Failure::Invalid);
    }
    for id in fat_sectors {
        let table = container.reserve(id)?;
        for offset in (0..sector).step_by(4) {
            container.fat.push(u32_at(table, offset)?);
        }
    }
    let directory = container.chain(u32_at(bytes, 48)?, MAX_DIRECTORY, None)?;
    struct Stream {
        kind: u8,
        start: u32,
        size: usize,
        offset: usize,
    }
    let entry = |index: u32| -> Result<Stream> {
        let offset = index as usize * 128;
        if offset + 128 > directory.len() {
            return Err(Failure::Invalid);
        }
        Ok(Stream {
            kind: directory[offset + 66],
            start: u32_at(&directory, offset + 116)?,
            size: usize::try_from(u64_at(&directory, offset + 120)?).map_err(|_| Failure::Invalid)?,
            offset,
        })
    };
    let root = entry(0)?;
    if root.kind != 5 {
        return Err(Failure::Invalid);
    }
    let mut pending = vec![u32_at(&directory, 76)?];
    let mut seen = std::collections::HashSet::new();
    let (mut info, mut package) = (None, None);
    while let Some(index) = pending.pop() {
        if index == u32::MAX {
            continue;
        }
        if !seen.insert(index) {
            return Err(Failure::Invalid);
        }
        let stream = entry(index)?;
        let length = usize::from(u16_at(&directory, stream.offset + 64)?);
        if !(2..=64).contains(&length) || length % 2 != 0 {
            return Err(Failure::Invalid);
        }
        let units: Vec<u16> = directory[stream.offset..stream.offset + length - 2]
            .chunks(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        let name = String::from_utf16_lossy(&units);
        pending.push(u32_at(&directory, stream.offset + 68)?);
        pending.push(u32_at(&directory, stream.offset + 72)?);
        let slot = match (stream.kind, name.as_str()) {
            (2, "EncryptionInfo") => &mut info,
            (2, "EncryptedPackage") => &mut package,
            _ => continue,
        };
        if slot.is_some() {
            return Err(Failure::Invalid);
        }
        *slot = Some(stream);
    }
    let (Some(info), Some(package)) = (info, package) else {
        return Err(Failure::NotOpenXml);
    };
    if info.size < 8 || info.size > 64 * 1024 || package.size < 24 || package.size > bytes.len() {
        return Err(Failure::Invalid);
    }
    let mut mini: Option<(Vec<u8>, Vec<u8>)> = None;
    let mut mini_used = std::collections::HashSet::new();
    let mut read = |stream: &Stream, container: &mut Container| -> Result<Vec<u8>> {
        if stream.size >= 4096 {
            return container.chain(stream.start, stream.size, Some(stream.size));
        }
        if mini.is_none() {
            let data = container.chain(root.start, root.size.min(bytes.len()), Some(root.size))?;
            let fat_size = u32_at(bytes, 64)? as usize * sector;
            let fat = container.chain(u32_at(bytes, 60)?, bytes.len(), Some(fat_size))?;
            mini = Some((data, fat));
        }
        let Some((data, fat)) = &mini else { return Err(Failure::Invalid) };
        let mut out = Vec::with_capacity(stream.size);
        let mut id = stream.start;
        let mut offset = 0;
        while offset < stream.size {
            let at = id as usize * 64;
            if !mini_used.insert(id) || at + 64 > data.len() || id as usize * 4 + 4 > fat.len() {
                return Err(Failure::Invalid);
            }
            out.extend_from_slice(&data[at..at + 64.min(stream.size - offset)]);
            offset += 64;
            id = u32_at(fat, id as usize * 4)?;
        }
        if id != END_OF_CHAIN {
            return Err(Failure::Invalid);
        }
        Ok(out)
    };
    let info = read(&info, &mut container)?;
    let package = read(&package, &mut container)?;
    Ok((info, package))
}

#[derive(Clone, Copy)]
enum Hash {
    Sha1,
    Sha256,
    Sha384,
    Sha512,
}

impl Hash {
    fn of(name: &str) -> Result<Self> {
        Ok(match name {
            "SHA1" => Hash::Sha1,
            "SHA256" => Hash::Sha256,
            "SHA384" => Hash::Sha384,
            "SHA512" => Hash::Sha512,
            _ => return Err(Failure::Unsupported),
        })
    }

    fn len(self) -> usize {
        match self {
            Hash::Sha1 => 20,
            Hash::Sha256 => 32,
            Hash::Sha384 => 48,
            Hash::Sha512 => 64,
        }
    }

    fn digest(self, parts: &[&[u8]]) -> Vec<u8> {
        fn run<D: Digest>(parts: &[&[u8]]) -> Vec<u8> {
            let mut hasher = D::new();
            for part in parts {
                hasher.update(part);
            }
            hasher.finalize().to_vec()
        }
        match self {
            Hash::Sha1 => run::<sha1::Sha1>(parts),
            Hash::Sha256 => run::<sha2::Sha256>(parts),
            Hash::Sha384 => run::<sha2::Sha384>(parts),
            Hash::Sha512 => run::<sha2::Sha512>(parts),
        }
    }

    fn hmac(self, key: &[u8], data: &[u8]) -> Vec<u8> {
        fn run<M: Mac + hmac::digest::KeyInit>(key: &[u8], data: &[u8]) -> Vec<u8> {
            let Ok(mut mac) = <M as hmac::digest::KeyInit>::new_from_slice(key) else {
                return Vec::new();
            };
            mac.update(data);
            mac.finalize().into_bytes().to_vec()
        }
        match self {
            Hash::Sha1 => run::<hmac::Hmac<sha1::Sha1>>(key, data),
            Hash::Sha256 => run::<hmac::Hmac<sha2::Sha256>>(key, data),
            Hash::Sha384 => run::<hmac::Hmac<sha2::Sha384>>(key, data),
            Hash::Sha512 => run::<hmac::Hmac<sha2::Sha512>>(key, data),
        }
    }
}

fn equal(left: &[u8], right: &[u8]) -> bool {
    left.len() == right.len() && left.iter().zip(right).fold(0u8, |d, (a, b)| d | (a ^ b)) == 0
}

/// `pad`: truncated or filled with 0x36 to `length`.
fn pad(bytes: &[u8], length: usize) -> Vec<u8> {
    let mut out = vec![0x36; length];
    let take = bytes.len().min(length);
    out[..take].copy_from_slice(&bytes[..take]);
    out
}

/// `passwordHash`: the salted UTF-16 password, hashed again `spins` times with a counter.
fn password_hash(hash: Hash, salt: &[u8], password: &str, spins: u32) -> Vec<u8> {
    let utf16: Vec<u8> = password.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let mut value = hash.digest(&[salt, &utf16]);
    for spin in 0..spins {
        value = hash.digest(&[&spin.to_le_bytes(), &value]);
    }
    value
}

fn cbc_decrypt(key: &[u8], iv: &[u8], data: &[u8]) -> Result<Vec<u8>> {
    if !data.len().is_multiple_of(16) || iv.len() != 16 {
        return Err(Failure::Invalid);
    }
    let mut out = data.to_vec();
    macro_rules! run {
        ($cipher:ty) => {{
            let mut decryptor = cbc::Decryptor::<$cipher>::new_from_slices(key, iv).map_err(|_| Failure::Invalid)?;
            for block in out.chunks_exact_mut(16) {
                decryptor.decrypt_block_mut(block.into());
            }
        }};
    }
    match key.len() {
        16 => run!(aes::Aes128),
        24 => run!(aes::Aes192),
        32 => run!(aes::Aes256),
        _ => return Err(Failure::Unsupported),
    }
    Ok(out)
}

fn ecb_decrypt(key: &[u8], data: &[u8]) -> Result<Vec<u8>> {
    if !data.len().is_multiple_of(16) {
        return Err(Failure::Invalid);
    }
    let mut out = data.to_vec();
    macro_rules! run {
        ($cipher:ty) => {{
            let cipher = <$cipher>::new_from_slice(key).map_err(|_| Failure::Invalid)?;
            for block in out.chunks_exact_mut(16) {
                cipher.decrypt_block(block.into());
            }
        }};
    }
    match key.len() {
        16 => run!(aes::Aes128),
        24 => run!(aes::Aes192),
        32 => run!(aes::Aes256),
        _ => return Err(Failure::Unsupported),
    }
    Ok(out)
}

fn base64(value: Option<&str>) -> Result<Vec<u8>> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD
        .decode(value.ok_or(Failure::Invalid)?)
        .map_err(|_| Failure::Invalid)
}

struct Parameters {
    hash: Hash,
    key_bytes: usize,
    salt: Vec<u8>,
}

fn parameters(node: roxmltree::Node) -> Result<Parameters> {
    let hash = Hash::of(node.attribute("hashAlgorithm").unwrap_or(""))?;
    let key_bytes = node.attribute("keyBits").and_then(|b| b.parse::<usize>().ok()).unwrap_or(0) / 8;
    if node.attribute("cipherAlgorithm") != Some("AES")
        || node.attribute("cipherChaining") != Some("ChainingModeCBC")
        || node.attribute("blockSize") != Some("16")
        || ![16, 24, 32].contains(&key_bytes)
    {
        return Err(Failure::Unsupported);
    }
    let salt = base64(node.attribute("saltValue"))?;
    let size = node.attribute("saltSize").and_then(|s| s.parse::<usize>().ok());
    if Some(salt.len()) != size || salt.is_empty() || salt.len() > 64 {
        return Err(Failure::Invalid);
    }
    Ok(Parameters { hash, key_bytes, salt })
}

const ENCRYPTION_NS: &str = "http://schemas.microsoft.com/office/2006/encryption";
const PASSWORD_NS: &str = "http://schemas.microsoft.com/office/2006/keyEncryptor/password";

fn agile(info: &[u8], package: &[u8], size: usize, password: Option<&str>) -> Result<Vec<u8>> {
    let xml = std::str::from_utf8(info.get(8..).ok_or(Failure::Invalid)?).map_err(|_| Failure::Invalid)?;
    let document = roxmltree::Document::parse(xml).map_err(|_| Failure::Invalid)?;
    let element = |ns: &str, name: &str| {
        document
            .descendants()
            .find(|node| node.tag_name().namespace() == Some(ns) && node.tag_name().name() == name)
    };
    let data = element(ENCRYPTION_NS, "keyData").ok_or(Failure::Invalid)?;
    let key = element(PASSWORD_NS, "encryptedKey").ok_or(Failure::Unsupported)?;
    let integrity = element(ENCRYPTION_NS, "dataIntegrity");
    let data_params = parameters(data)?;
    let key_params = parameters(key)?;
    let spins = key
        .attribute("spinCount")
        .and_then(|s| s.parse::<u32>().ok())
        .filter(|s| *s <= 1_000_000)
        .ok_or(Failure::Unsupported)?;
    let password = password.ok_or(Failure::PasswordRequired)?;
    let secret = password_hash(key_params.hash, &key_params.salt, password, spins);
    let key_value = |value: Option<&str>, block: [u8; 8]| -> Result<Vec<u8>> {
        let aes_key = pad(&key_params.hash.digest(&[&secret, &block]), key_params.key_bytes);
        cbc_decrypt(&aes_key, &pad(&key_params.salt, 16), &base64(value)?)
    };
    let verifier = key_value(key.attribute("encryptedVerifierHashInput"), [0xfe, 0xa7, 0xd2, 0x76, 0x3b, 0x4b, 0x9e, 0x79])?;
    let expected = key_value(key.attribute("encryptedVerifierHashValue"), [0xd7, 0xaa, 0x0f, 0x6d, 0x30, 0x61, 0x34, 0x4e])?;
    let actual = key_params.hash.digest(&[verifier.get(..key_params.salt.len()).ok_or(Failure::Invalid)?]);
    if !equal(&actual, expected.get(..actual.len()).ok_or(Failure::WrongPassword)?) {
        return Err(Failure::WrongPassword);
    }
    let mut data_key = key_value(key.attribute("encryptedKeyValue"), [0x14, 0x6e, 0x0b, 0xe7, 0xab, 0xac, 0xd0, 0xd6])?;
    data_key.truncate(data_params.key_bytes);
    let decrypt = |block: &[u8], value: &[u8]| {
        cbc_decrypt(&data_key, &pad(&data_params.hash.digest(&[&data_params.salt, block]), 16), value)
    };
    if let Some(integrity) = integrity {
        let length = data_params.hash.len();
        let hmac_key = decrypt(&[0x5f, 0xb2, 0xad, 0x01, 0x0c, 0xb9, 0xe1, 0xf6], &base64(integrity.attribute("encryptedHmacKey"))?)?;
        let digest = decrypt(&[0xa0, 0x67, 0x7f, 0x02, 0xb2, 0x2c, 0x84, 0x33], &base64(integrity.attribute("encryptedHmacValue"))?)?;
        let mac = data_params.hash.hmac(hmac_key.get(..length).ok_or(Failure::Invalid)?, package);
        if !equal(&mac, digest.get(..length).ok_or(Failure::Invalid)?) {
            return Err(Failure::Invalid);
        }
    }
    let mut out = Vec::with_capacity(size);
    let mut offset = 0;
    while offset < size {
        let length = (size - offset).min(4096);
        let start = 8 + offset;
        let chunk = package.get(start..start + length.div_ceil(16) * 16).ok_or(Failure::Invalid)?;
        let plain = decrypt(&((offset / 4096) as u32).to_le_bytes(), chunk)?;
        out.extend_from_slice(&plain[..length]);
        offset += 4096;
    }
    Ok(out)
}

fn standard(info: &[u8], package: &[u8], size: usize, password: Option<&str>) -> Result<Vec<u8>> {
    if info.len() < 44 {
        return Err(Failure::Invalid);
    }
    let verifier_at = 12 + u32_at(info, 8)? as usize;
    let key_bits = u32_at(info, 28)?;
    let algorithm = u32_at(info, 20)?;
    if ![128, 192, 256].contains(&key_bits) || algorithm != 0x660e + (key_bits - 128) / 64 || u32_at(info, 24)? != 0x8004 {
        return Err(Failure::Unsupported);
    }
    if verifier_at < 44
        || verifier_at + 72 > info.len()
        || u32_at(info, verifier_at)? != 16
        || u32_at(info, verifier_at + 36)? != 20
    {
        return Err(Failure::Invalid);
    }
    let password = password.ok_or(Failure::PasswordRequired)?;
    let salt = &info[verifier_at + 4..verifier_at + 20];
    let secret = password_hash(Hash::Sha1, salt, password, 50_000);
    let hash = Hash::Sha1.digest(&[&secret, &0u32.to_le_bytes()]);
    let mut key: Vec<u8> = [0x36u8, 0x5c]
        .iter()
        .flat_map(|byte| {
            let mut block = [*byte; 64];
            for (slot, value) in block.iter_mut().zip(&hash) {
                *slot = value ^ byte;
            }
            Hash::Sha1.digest(&[&block])
        })
        .collect();
    key.truncate(key_bits as usize / 8);
    let verifier = ecb_decrypt(&key, &info[verifier_at + 20..verifier_at + 36])?;
    let digest = ecb_decrypt(&key, &info[verifier_at + 40..verifier_at + 72])?;
    if !equal(&Hash::Sha1.digest(&[&verifier]), &digest[..20]) {
        return Err(Failure::WrongPassword);
    }
    let mut plain = ecb_decrypt(&key, package.get(8..).ok_or(Failure::Invalid)?)?;
    plain.truncate(size);
    Ok(plain)
}

/// `decryptOffice`: the Open XML package inside, once `password` opens it.
pub fn decrypt(bytes: &[u8], password: Option<&str>) -> Result<Vec<u8>> {
    let (info, package) = streams(bytes)?;
    let size = usize::try_from(u64_at(&package, 0)?).map_err(|_| Failure::Invalid)?;
    if size < 22 || size.div_ceil(16) * 16 != package.len() - 8 {
        return Err(Failure::Invalid);
    }
    match (u16_at(&info, 0)?, u16_at(&info, 2)?) {
        (4, 4) => agile(&info, &package, size, password),
        (2..=4, 2) => standard(&info, &package, size, password),
        _ => Err(Failure::Unsupported),
    }
}

#[cfg(test)]
mod tests {
    use super::{Failure, decrypt, is_compound};

    const LOCKED: &[u8] = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../web/test/fixtures/file-passwords/locked.docx"
    ));
    const STANDARD: &[u8] = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../web/test/fixtures/file-passwords/standard.docx"
    ));

    #[test]
    fn locked_documents_open_with_their_password() {
        assert!(is_compound(LOCKED));
        assert_eq!(decrypt(LOCKED, None).unwrap_err(), Failure::PasswordRequired);
        assert_eq!(decrypt(LOCKED, Some("wrong")).unwrap_err(), Failure::WrongPassword);
        let plain = decrypt(LOCKED, Some("open me")).unwrap();
        assert!(plain.starts_with(b"PK\x03\x04"));
        let document = betteroffice_docx::Document::open(&plain).unwrap();
        let text: String = document.paragraphs().into_iter().map(betteroffice_docx::get_paragraph_text).collect();
        assert!(text.contains("Unlocked Word"), "{text}");
        let standard = decrypt(STANDARD, Some("open me")).unwrap();
        assert!(standard.starts_with(b"PK\x03\x04"));
    }
}
