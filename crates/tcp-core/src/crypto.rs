//! `GetPasswordHash` (Tor iterated/salted SHA-1 S2K), `RandomString`, hex helpers, legacy `Crypt`/`Decrypt`.
//!
//! Legacy obfuscation is retained because `Main.pas` still uses it for ControlPassword;
//! it is not encryption and must not be used to protect new secrets.

use rand::RngExt;
use sha1::{Digest, Sha1};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum CryptoError {
    #[error(transparent)]
    Hex(#[from] hex::FromHexError),
    #[error("hex text does not decode to valid UTF-8")]
    Utf8(#[from] std::string::FromUtf8Error),
    #[error("legacy text contains invalid UTF-16")]
    Utf16(#[from] std::string::FromUtf16Error),
}

pub fn bytes_to_hex(bytes: &[u8]) -> String {
    hex::encode_upper(bytes)
}
pub fn hex_to_bytes(text: &str) -> Result<Vec<u8>, CryptoError> {
    Ok(hex::decode(text)?)
}

/// Delphi uses at least two hex digits per UTF-16 code unit (not UTF-8 bytes).
pub fn str_to_hex(text: &str) -> String {
    text.encode_utf16().map(|c| format!("{c:02X}")).collect()
}

/// Delphi decodes pairs to character values, not to UTF-8; an odd trailing digit is ignored.
pub fn hex_to_str(text: &str) -> Result<String, CryptoError> {
    let bytes = text.as_bytes();
    let bytes = hex::decode(&bytes[..bytes.len() / 2 * 2])?;
    Ok(bytes.into_iter().map(char::from).collect())
}

pub fn random_string(length: usize) -> String {
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let mut rng = rand::rng();
    (0..length)
        .map(|_| char::from(ALPHABET[rng.random_range(0..ALPHABET.len())]))
        .collect()
}

fn s2k(password: &[u8], salt: &[u8], code: u8) -> [u8; 20] {
    let material = [salt, password].concat();
    let count = ((16 + usize::from(code & 15)) << ((code >> 4) + 6)).max(material.len());
    let mut hash = Sha1::new();
    let mut remaining = count;
    while remaining > 0 {
        let n = remaining.min(material.len());
        hash.update(&material[..n]);
        remaining -= n;
    }
    hash.finalize().into()
}

pub fn get_password_hash(password: &str) -> String {
    if password.is_empty() {
        return String::new();
    }
    let salt: [u8; 8] = rand::random();
    get_password_hash_with_salt(password, &salt)
}

pub fn get_password_hash_with_salt(password: &str, salt: &[u8; 8]) -> String {
    if password.is_empty() {
        return String::new();
    }
    format!(
        "16:{}60{}",
        bytes_to_hex(salt),
        bytes_to_hex(&s2k(password.as_bytes(), salt, 0x60))
    )
}

pub fn verify_password_hash(password: &str, encoded: &str) -> bool {
    let Some(encoded) = encoded.strip_prefix("16:") else {
        return false;
    };
    let Ok(data) = hex::decode(encoded) else {
        return false;
    };
    if data.len() != 29 {
        return false;
    }
    let digest = s2k(password.as_bytes(), &data[..8], data[8]);
    digest
        .iter()
        .zip(&data[9..])
        .fold(0u8, |diff, (a, b)| diff | (a ^ b))
        == 0
}

/// Compatibility only: reversible addition of UTF-16 code units, serialized as hex.
pub fn crypt(text: &str, key: &str) -> String {
    if text.is_empty() || key.is_empty() {
        return String::new();
    }
    let key: Vec<_> = key.encode_utf16().collect();
    text.encode_utf16()
        .enumerate()
        .map(|(i, c)| {
            format!(
                "{:02X}",
                c.wrapping_add(key[i % key.len()].wrapping_sub(u16::from(b'0')))
            )
        })
        .collect()
}

pub fn decrypt(text: &str, key: &str) -> Result<String, CryptoError> {
    if text.is_empty() || key.is_empty() {
        return Ok(String::new());
    }
    let text = hex_to_str(text)?;
    let key: Vec<_> = key.encode_utf16().collect();
    let units: Vec<_> = text
        .encode_utf16()
        .enumerate()
        .map(|(i, c)| c.wrapping_sub(key[i % key.len()].wrapping_sub(u16::from(b'0'))))
        .collect();
    Ok(String::from_utf16(&units)?)
}
