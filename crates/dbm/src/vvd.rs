//! Parser for VOCALOID3 `.vvd` (Virtual Voice Description) metadata files.

use std::fs;
use std::path::Path;
use v3_core::V3Error;

/// Decoded key-value metadata stored in a `.vvd` file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VvdMetadata {
    pub id: String,
    pub format: String,
    pub voice_id: String,
    pub voice_name: String,
    pub entries: Vec<(String, String)>,
}

impl VvdMetadata {
    /// Decode raw `.vvd` bytes using the observed `0x1a` XOR transform on bytes `> 0x20`.
    pub fn decode_text(bytes: &[u8]) -> String {
        let decoded: Vec<u8> = bytes
            .iter()
            .map(|&b| if b > 0x20 { b ^ 0x1a } else { b })
            .collect();
        String::from_utf8_lossy(&decoded).into_owned()
    }

    /// Parse `.vvd` bytes into structured voice metadata.
    pub fn parse(bytes: &[u8]) -> Result<Self, V3Error> {
        let text = Self::decode_text(bytes);
        let mut meta = Self::default();

        for raw_line in text.lines() {
            let line = raw_line.trim();
            if line.is_empty() {
                continue;
            }
            let Some((lhs, rhs)) = line.split_once('=') else {
                continue;
            };
            let key = unquote(lhs.trim());
            let val = unquote(rhs.trim());
            match key.as_str() {
                "ID" => meta.id = val.clone(),
                "FORMAT" => meta.format = val.clone(),
                "VOICEIDSTR" => meta.voice_id = val.clone(),
                "VOICENAME" => meta.voice_name = val.clone(),
                _ => {}
            }
            meta.entries.push((key, val));
        }

        if meta.voice_id.is_empty() && meta.voice_name.is_empty() && meta.entries.is_empty() {
            return Err(V3Error::InvalidFormat(
                "no valid key=value entries found in .vvd file".into(),
            ));
        }

        Ok(meta)
    }

    /// Load and parse a `.vvd` file from disk.
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self, V3Error> {
        let bytes = fs::read(path)?;
        Self::parse(&bytes)
    }
}

fn unquote(s: &str) -> String {
    s.strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
        .unwrap_or(s)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_xor_vvd() {
        let plain = "\"ID\" = \"VOCALOID VIRTUAL VOICE\"\r\n\"VOICENAME\" = \"IA\"\r\n\"VOICEIDSTR\" = \"TEST1234\"\r\n";
        let encoded: Vec<u8> = plain
            .bytes()
            .map(|b| if b > 0x20 { b ^ 0x1a } else { b })
            .collect();
        let meta = VvdMetadata::parse(&encoded).unwrap();
        assert_eq!(meta.id, "VOCALOID VIRTUAL VOICE");
        assert_eq!(meta.voice_name, "IA");
        assert_eq!(meta.voice_id, "TEST1234");
    }
}
