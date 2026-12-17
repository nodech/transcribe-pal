use std::{collections::BTreeSet, path::Path, str::FromStr};

use anyhow::Result;
use serde::Deserialize;

use crate::{
    model::{
        FilePath, FileSize,
        hash::{Hash, Sha256},
        line_parser::{LineParseError, LineParser},
    },
    transcribe::ModelKind,
};

pub type ModelVersion = String;

#[derive(Debug, thiserror::Error)]
pub enum ModelManifestParseError {
    #[error(transparent)]
    LineParseError(#[from] LineParseError),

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

fn parse_download_file(
    parser: &mut LineParser<'_>,
) -> Result<Option<ModelManifestFile>, ModelManifestParseError> {
    parser
        .next()
        .map(|line| -> Result<ModelManifestFile, ModelManifestParseError> {
            let url = line.value;
            let file_name = parser.string_line("file_path")?;
            let file_hash = parser.hash::<Sha256>("file_hash")?;
            let size = parser.usize("file_size")?;

            Ok(ModelManifestFile {
                url: url::Url::parse(&url)?,
                path: FilePath::new(file_name.value),
                sha256: file_hash,
                size: size as FileSize,
            })
        })
        .transpose()
}

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
pub struct ModelManifest {
    #[serde(rename = "schema_version")]
    pub version: usize,
    pub model_version: ModelVersion,
    #[serde(rename = "model")]
    pub model_name: ModelKind,
    #[serde(rename = "license")]
    pub license_name: String,
    pub license_url: url::Url,
    #[serde(rename = "homepage")]
    pub homepage_url: url::Url,

    #[serde(rename = "files")]
    // pub download_files: BTreeMap<FilePath, ModelManifestFile>,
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
        let mut parser = LineParser::new(data.lines());

        let version = parser.usize("version")?;

        if version != 1 {
            return Err(ModelManifestParseError::UnsupportedVersion(version));
        }

        let model_version = parser.string("model_version")?;
        let name = parser.model_kind("name")?;
        let license_name = parser.string("license_name")?;
        let license_url = parser.url("license_url")?;
        let homepage_url = parser.url("homepage_url")?;

        let mut download_files = Vec::new();

        while let Some(file) = parse_download_file(&mut parser)? {
            download_files.push(file);
        }

        let manifest = Self {
            version,
            model_version,
            model_name: name,
            license_name,
            license_url,
            homepage_url,

            download_files,
        };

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

    #[test]
    fn decode_manifest() {
        const MANIFEST: &str = "1
1.0.0
parakeet
license-name
https://license-url/
https://homepage-url/
https://download-url/0000000000000000000000000000000000000001/file1
file1
0000000000000000000000000000000000000000000000000000000000000002
512
https://download-url/0000000000000000000000000000000000000001/file2.onnx
file2.onnx
0000000000000000000000000000000000000000000000000000000000000003
256
";
        let manifest: ModelManifest = MANIFEST.parse().unwrap();

        assert_eq!(manifest.version, 1);
        assert_eq!(manifest.model_version, "1.0.0");
        assert_eq!(manifest.model_name, ModelKind::Parakeet);
        assert_eq!(manifest.license_name, "license-name");
        assert_eq!(manifest.license_url.as_str(), "https://license-url/");
        assert_eq!(manifest.homepage_url.as_str(), "https://homepage-url/");
        // assert_eq!(manifest.size_on_disk, 768);

        assert_eq!(manifest.download_files.len(), 2);

        assert_eq!(manifest.download_files[0].path.as_str(), "file1");

        assert_eq!(
            manifest.download_files[0].url.as_str(),
            "https://download-url/0000000000000000000000000000000000000001/file1"
        );

        assert_eq!(
            manifest.download_files[0].sha256.as_str(),
            "0000000000000000000000000000000000000000000000000000000000000002"
        );
        assert_eq!(manifest.download_files[0].size, 512);

        assert_eq!(manifest.download_files[1].path.as_str(), "file2.onnx");

        assert_eq!(
            manifest.download_files[1].url.as_str(),
            "https://download-url/0000000000000000000000000000000000000001/file2.onnx"
        );

        assert_eq!(
            manifest.download_files[1].sha256.as_str(),
            "0000000000000000000000000000000000000000000000000000000000000003"
        );
        assert_eq!(manifest.download_files[1].size, 256);
    }
}
