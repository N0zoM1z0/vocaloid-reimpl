//! Clean-room reader for local VOCALOID3 voicebanks and expression databases.
//!
//! Targets `.vvd` metadata, `.ddi` unit index trees, and `.ddb` acoustic payloads
//! (`FRM2` sinusoidal-modeling frames and `SND ` raw PCM segments).
//!
//! This crate is strictly read-only and operates only on user-owned local files.

pub mod ddb;
pub mod ddi;
pub mod exp;
pub mod vvd;

use std::fs;
use std::path::{Path, PathBuf};
use v3_core::V3Error;

pub use ddb::{DdbChunk, DdbReader, EnvelopeCurve, EprResonance, EprSource, SmsFrame, SndChunk};
pub use ddi::{DdiChunk, DdiFile, DdiStats, PhonemeGroup, PhoneticDictionary, UnitPartMeta};
pub use exp::{BinaryExpressionIndex, ExpressionCatalog, VibratoPreset};
pub use vvd::VvdMetadata;

/// Discovered voicebank file bundle on disk (typically under a CompID directory).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceBankBundle {
    pub root_dir: PathBuf,
    pub vvd_path: Option<PathBuf>,
    pub ddi_path: Option<PathBuf>,
    pub ddb_path: Option<PathBuf>,
    pub vvd_bytes: u64,
    pub ddi_bytes: u64,
    pub ddb_bytes: u64,
}

/// First N-byte header fingerprint for rapid format diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileMagic {
    pub bytes: Vec<u8>,
    pub ascii_preview: String,
}

impl FileMagic {
    pub fn read_prefix(path: impl AsRef<Path>, max_len: usize) -> Result<Self, V3Error> {
        let mut file = fs::File::open(path)?;
        let mut buf = vec![0u8; max_len];
        let n = std::io::Read::read(&mut file, &mut buf)?;
        buf.truncate(n);
        let ascii_preview = buf
            .iter()
            .map(|&b| {
                if (0x20..=0x7e).contains(&b) {
                    char::from(b)
                } else {
                    '.'
                }
            })
            .collect();
        Ok(Self {
            bytes: buf,
            ascii_preview,
        })
    }
}

/// Scan a directory for a VOCALOID3 voicebank bundle (`.vvd`, `.ddi`, `.ddb`).
pub fn discover_voicebank_bundle(dir: impl AsRef<Path>) -> Result<VoiceBankBundle, V3Error> {
    let root_dir = dir.as_ref().to_path_buf();
    let mut bundle = VoiceBankBundle {
        root_dir: root_dir.clone(),
        vvd_path: None,
        ddi_path: None,
        ddb_path: None,
        vvd_bytes: 0,
        ddi_bytes: 0,
        ddb_bytes: 0,
    };

    for entry in fs::read_dir(&root_dir)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let len = entry.metadata()?.len();
        match path
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase())
            .as_deref()
        {
            Some("vvd") => {
                bundle.vvd_path = Some(path);
                bundle.vvd_bytes = len;
            }
            Some("ddi") => {
                bundle.ddi_path = Some(path);
                bundle.ddi_bytes = len;
            }
            Some("ddb") => {
                bundle.ddb_path = Some(path);
                bundle.ddb_bytes = len;
            }
            _ => {}
        }
    }

    Ok(bundle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_bundle_extensions() {
        let dir = std::env::temp_dir().join("v3_dbm_bundle_test");
        let _ = fs::create_dir_all(&dir);
        fs::write(dir.join("test.vvd"), b"VVD!").unwrap();
        fs::write(dir.join("test.ddi"), b"DDI_HDR").unwrap();
        fs::write(dir.join("test.ddb"), b"DDB_DATA_123").unwrap();

        let bundle = discover_voicebank_bundle(&dir).unwrap();
        let _ = fs::remove_dir_all(&dir);

        assert_eq!(bundle.vvd_bytes, 4);
        assert_eq!(bundle.ddi_bytes, 7);
        assert_eq!(bundle.ddb_bytes, 12);
    }
}
