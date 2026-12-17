use std::{collections::BTreeSet, path::Path, str::FromStr};

use anyhow::Result;
use serde::Deserialize;

use crate::{
    model::{
        FilePath, FileSize,
        hash::{Hash, Sha256},
    },
    transcribe::ModelKind,
};

pub type ModelVersion = String;

#[derive(Debug, thiserror::Error)]
pub enum ModelManifestParseError {
    #[error(transparent)]
    DeserializeError(#[from] toml::de::Error),

    #[error("Unsupported version {0}")]
    UnsupportedVersion(usize),

    #[error("Duplicate file entry: \"{0}\"")]
    DuplicateFileEntry(FilePath),

    #[error("Could not parse url: {0}")]
    ParseUrlError(#[from] url::ParseError),
}

#[derive(Debug, Deserialize)]
pub struct ModelManifestFile {
    pub url: url::Url,
    pub path: FilePath,
    pub sha256: Hash<Sha256>,
    pub size: FileSize,
}

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
pub struct ModelManifest {
    #[serde(rename = "schema_version")]
    pub version: usize,

    #[serde(rename = "model")]
    pub model_name: ModelKind,
    pub model_version: ModelVersion,

    #[serde(rename = "license")]
    pub license_name: String,
    pub license_url: url::Url,

    #[serde(rename = "homepage")]
    pub homepage_url: url::Url,

    #[serde(rename = "files")]
    pub download_files: Vec<ModelManifestFile>,
}

impl ModelManifest {
    pub fn size_on_disk(&self) -> u64 {
        self.download_files.iter().fold(0, |acc, n| acc + n.size)
    }

    pub fn model_path(&self) -> &Path {
        Path::new(self.model_name.as_str())
    }

    fn validate(&self) -> Result<(), ModelManifestParseError> {
        if self.version != 1 {
            return Err(ModelManifestParseError::UnsupportedVersion(
                self.version,
            ));
        }

        let mut dedupe = BTreeSet::new();

        for file in &self.download_files {
            if dedupe.contains(&file.path) {
                return Err(ModelManifestParseError::DuplicateFileEntry(
                    file.path.clone(),
                ));
            }

            dedupe.insert(&file.path);
        }

        Ok(())
    }
}

impl FromStr for ModelManifest {
    type Err = ModelManifestParseError;

    fn from_str(data: &str) -> Result<Self, Self::Err> {
        let manifest: Self = toml::from_str(data)?;
        manifest.validate()?;
        Ok(manifest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_manifest() {
        const MANIFEST: &str = r#"
schema_version = 1
model = "parakeet"
model_version = "1.0.0"
license = "license-name"
license_url = "https://license-url/"
homepage = "https://homepage/"

[[files]]
url = "https://download-url/file1"
sha256 = "0000000000000000000000000000000000000000000000000000000000000002"
path = "file1"
size = 512

[[files]]
url = "https://download-url/file2"
sha256 = "0000000000000000000000000000000000000000000000000000000000000003"
path = "file2.onxx"
size = 256
"#;

        let manifest: ModelManifest = toml::from_str(MANIFEST).unwrap();
        manifest.validate().unwrap();

        println!("manifest: {:?}", manifest);
    }
}
