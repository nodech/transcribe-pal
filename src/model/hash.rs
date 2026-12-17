use std::{fs, io::Read, marker::PhantomData, path::Path, str::FromStr};

use serde::Deserialize;
use sha1::Digest;

const HEX_CHARS_LOWER: &[u8; 16] = b"0123456789abcdef";

#[derive(Debug, thiserror::Error)]
#[error("Could not parse hash")]
pub struct IncorrectHash;

pub trait HashKind {
    const HEX_SIZE: usize;
    type Hasher: Digest;
}

#[allow(dead_code)]
#[derive(Debug, PartialEq, Eq, Clone)]
pub struct Sha1;

impl HashKind for Sha1 {
    type Hasher = sha1::Sha1;
    const HEX_SIZE: usize = 40;
}

#[derive(Debug, PartialEq, Eq, Clone)]
pub struct Sha256;

impl HashKind for Sha256 {
    type Hasher = sha2::Sha256;
    const HEX_SIZE: usize = 64;
}

#[derive(Debug, PartialEq, Eq, Clone)]
pub struct Hash<T: HashKind> {
    inner: String,
    _size: PhantomData<T>,
}

impl<T: HashKind> Hash<T> {
    #[allow(dead_code)]
    pub fn as_str(&self) -> &str {
        &self.inner
    }
}

impl<T: HashKind> FromStr for Hash<T> {
    type Err = IncorrectHash;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s.len() != T::HEX_SIZE || !s.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(IncorrectHash);
        }

        Ok(Self { inner: s.to_owned(), _size: PhantomData })
    }
}

impl<T: HashKind> std::fmt::Display for Hash<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.inner)
    }
}

impl<'de, T: HashKind> Deserialize<'de> for Hash<T> {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;

        value.parse().map_err(serde::de::Error::custom)
    }
}

pub fn hash_file<H: HashKind>(file: &Path) -> std::io::Result<Hash<H>> {
    let mut file = fs::OpenOptions::new().read(true).open(file)?;
    let mut hasher = H::Hasher::new();

    let mut buf = [0u8; 256 * 1024];

    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }

    Ok(Hash::<H> { inner: hex_encode(hasher.finalize()), _size: PhantomData })
}

fn hex_encode(bytes: impl AsRef<[u8]>) -> String {
    let bytes = bytes.as_ref();
    let mut out = String::with_capacity(bytes.len() * 2);

    for &byte in bytes {
        out.push(HEX_CHARS_LOWER[(byte >> 4) as usize] as char);
        out.push(HEX_CHARS_LOWER[(byte & 0xf) as usize] as char);
    }

    out
}
