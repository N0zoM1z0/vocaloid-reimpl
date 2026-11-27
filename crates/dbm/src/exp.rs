//! Clean-room parser for VOCALOID3 expression databases (`vexp1.ved` + `*.aic` vibrato presets).
//!
//! `.ved` files use the same XOR `0x1a` byte obfuscation (for bytes `> 0x20`) as `.vvd` files.
//! `.aic` files are plain-text INI definitions specifying vibrato length, depth, and rate curves.

use crate::ddb::{EnvelopeCurve, parse_env_chunk};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use v3_core::V3Error;

fn decode_ved_bytes(raw: &[u8]) -> Vec<u8> {
    raw.iter()
        .map(|&b| if b > 0x20 { b ^ 0x1a } else { b })
        .collect()
}

/// A single vibrato expression preset loaded from `vexp1.ved` + its `.aic` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VibratoPreset {
    pub id: u8,
    pub style_group: String,
    pub aic_filename: String,
    pub display_name: String,
    pub length_ticks: u32,
    pub start_depth: u8,
    pub end_depth: u8,
    pub start_rate: u8,
    pub end_rate: u8,
}

/// Binary expression database (`expa2.ddi`) summary and extracted `ENV ` curves.
#[derive(Debug, Clone, Default)]
pub struct BinaryExpressionIndex {
    pub total_bytes: usize,
    pub timbre_model_count: usize,
    pub vibrato_group_count: usize,
    pub env_curves: Vec<EnvelopeCurve>,
}

impl BinaryExpressionIndex {
    /// Load and parse a binary VOCALOID3 expression index (e.g. `vexp1/expa2.ddi`).
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self, V3Error> {
        let data = fs::read(path)?;
        Self::parse(&data)
    }

    /// Parse binary `expa2.ddi` bytes, extracting embedded `ENV ` expression curves and chunk counts.
    pub fn parse(data: &[u8]) -> Result<Self, V3Error> {
        if data.len() < 24 {
            return Err(V3Error::InvalidFormat("expa2.ddi shorter than header".into()));
        }
        let mut idx = Self {
            total_bytes: data.len(),
            timbre_model_count: 0,
            vibrato_group_count: 0,
            env_curves: Vec::new(),
        };

        // Scan 4CC headers cleanly to count `TMM ` / `VIB ` blocks and decode all `ENV ` curves.
        let mut pos = 0usize;
        while pos + 8 <= data.len() {
            match &data[pos..pos + 4] {
                b"TMM " => {
                    idx.timbre_model_count += 1;
                    pos += 4;
                }
                b"VIB " => {
                    idx.vibrato_group_count += 1;
                    pos += 4;
                }
                b"ENV " => {
                    if let Ok((curve, next_pos)) = parse_env_chunk(data, pos) {
                        idx.env_curves.push(curve);
                        pos = next_pos.max(pos + 4);
                    } else {
                        pos += 4;
                    }
                }
                _ => {
                    pos += 1;
                }
            }
        }
        Ok(idx)
    }
}

/// Catalog of parsed expression presets from an `expdbdir` directory.
#[derive(Debug, Clone, Default)]
pub struct ExpressionCatalog {
    pub exp_db_name: String,
    pub vibratos: HashMap<u8, VibratoPreset>,
    pub binary_index: Option<BinaryExpressionIndex>,
}

impl ExpressionCatalog {
    /// Load `vexp1.ved`, sibling `vexp1/*.aic` presets, and `vexp1/expa2.ddi` from `expdbdir`.
    pub fn load_from_expdbdir(expdb_dir: impl AsRef<Path>) -> Result<Self, V3Error> {
        let root = expdb_dir.as_ref();
        let ved_path = root.join("vexp1.ved");
        let raw = fs::read(&ved_path)?;
        let decoded = decode_ved_bytes(&raw);
        let text = String::from_utf8_lossy(&decoded);
        let mut catalog = Self::parse_ved_text(&text);

        let sub = root.join("vexp1");
        for preset in catalog.vibratos.values_mut() {
            let aic_path = sub.join(&preset.aic_filename);
            if let Ok(aic_text) = fs::read_to_string(&aic_path) {
                apply_aic_text(preset, &aic_text);
            }
        }
        let expa2_ddi = sub.join("expa2.ddi");
        if expa2_ddi.exists()
            && let Ok(bin_idx) = BinaryExpressionIndex::from_file(&expa2_ddi)
        {
            catalog.binary_index = Some(bin_idx);
        }
        Ok(catalog)
    }

    /// Parse decoded `.ved` INI-like text into an [`ExpressionCatalog`].
    pub fn parse_ved_text(text: &str) -> Self {
        let mut catalog = Self::default();
        let mut section = String::new();

        for raw_line in text.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with(';') {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                section = line[1..line.len() - 1].to_ascii_uppercase();
                continue;
            }
            if section == "COMMON"
                && let Some((k, v)) = line.split_once('=')
            {
                let key = k.trim().trim_matches('"');
                let val = v.trim().trim_matches('"');
                if key.eq_ignore_ascii_case("EXPDBNAME") {
                    catalog.exp_db_name = val.to_string();
                }
            } else if section == "VIBRATO" {
                let fields: Vec<&str> = line
                    .split(',')
                    .map(|s| s.trim().trim_matches('"'))
                    .collect();
                if fields.len() >= 5
                    && let Ok(id) = fields[0].parse::<u8>()
                {
                    catalog.vibratos.insert(
                        id,
                        VibratoPreset {
                            id,
                            style_group: fields[2].to_string(),
                            aic_filename: fields[3].to_string(),
                            display_name: fields[4].to_string(),
                            length_ticks: 480,
                            start_depth: 64,
                            end_depth: 64,
                            start_rate: 50,
                            end_rate: 50,
                        },
                    );
                }
            }
        }
        catalog
    }

    /// Built-in default preset parameters matching Yamaha's standard `vexp1` vibrato types `1..=16`.
    pub fn builtin_vibrato(vib_type: u8) -> (u8, u8, u8, u8) {
        // Returns (start_depth, end_depth, start_rate, end_rate)
        match vib_type {
            1 => (64, 64, 50, 50),  // Normal Type 1
            2 => (64, 48, 50, 50),  // Normal Type 2
            3 => (48, 64, 50, 50),  // Normal Type 3
            4 => (64, 32, 50, 45),  // Normal Type 4
            5 => (96, 96, 56, 56),  // Extreme Type 1
            6 => (96, 64, 56, 56),  // Extreme Type 2
            7 => (64, 96, 56, 56),  // Extreme Type 3
            8 => (96, 48, 56, 50),  // Extreme Type 4
            9 => (64, 64, 72, 72),  // Fast Type 1
            10 => (64, 48, 72, 72), // Fast Type 2
            11 => (48, 64, 72, 72), // Fast Type 3
            12 => (64, 32, 72, 64), // Fast Type 4
            13 => (36, 36, 48, 48), // Slight Type 1
            14 => (36, 24, 48, 48), // Slight Type 2
            15 => (24, 36, 48, 48), // Slight Type 3
            16 => (36, 18, 48, 44), // Slight Type 4
            _ => (64, 64, 50, 50),
        }
    }
}

fn apply_aic_text(preset: &mut VibratoPreset, text: &str) {
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('[') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let key = k.trim();
            let val = v.trim();
            match key {
                "Length" => {
                    if let Ok(n) = val.parse::<u32>() {
                        preset.length_ticks = n;
                    }
                }
                "StartDepth" => {
                    if let Ok(n) = val.parse::<u8>() {
                        preset.start_depth = n;
                    }
                }
                "EndDepth" => {
                    if let Ok(n) = val.parse::<u8>() {
                        preset.end_depth = n;
                    }
                }
                "StartRate" => {
                    if let Ok(n) = val.parse::<u8>() {
                        preset.start_rate = n;
                    }
                }
                "EndRate" => {
                    if let Ok(n) = val.parse::<u8>() {
                        preset.end_rate = n;
                    }
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ved_and_aic_vibrato_presets() {
        let ved = r#"
"ID" = "VOCALOID VIRTUAL EXPRESSION"
[Common]
"EXPDBNAME" = "EXPA2"
[VIBRATO]
1,1,"normal","normal2_type1.aic","[Normal] Type 1","Standard","YAMAHA",0
5,5,"extreme","extreme2_type1.aic","[Extreme] Type 1","Standard","YAMAHA",0
"#;
        let mut cat = ExpressionCatalog::parse_ved_text(ved);
        assert_eq!(cat.exp_db_name, "EXPA2");
        assert_eq!(cat.vibratos.len(), 2);
        let aic = "[Common]\nArticulation=Vibrato\n[Parameter]\nLength=480\nStartDepth=88\nEndDepth=42\nStartRate=60\nEndRate=52\n";
        apply_aic_text(cat.vibratos.get_mut(&5).unwrap(), aic);
        let p5 = &cat.vibratos[&5];
        assert_eq!(p5.start_depth, 88);
        assert_eq!(p5.end_depth, 42);
        assert_eq!(p5.start_rate, 60);
        assert_eq!(p5.end_rate, 52);
    }

    #[test]
    fn parses_synthetic_binary_expression_index() {
        let mut buf = vec![0u8; 8];
        buf.extend_from_slice(b"ARR ");
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(b"TMM ");
        buf.extend_from_slice(b"VIB ");
        // Synthetic ENV chunk with 2 raw f32 points (0.0 -> 0.5, 1.0 -> 1.0)
        buf.extend_from_slice(b"ENV ");
        buf.extend_from_slice(&36u32.to_le_bytes()); // chunk_size = 28 + 8
        buf.extend_from_slice(&0u32.to_le_bytes()); // flags = raw y-only
        buf.extend_from_slice(&8u32.to_le_bytes()); // payload_len = 8
        buf.extend_from_slice(&0.0_f32.to_le_bytes());
        buf.extend_from_slice(&1.0_f32.to_le_bytes());
        buf.extend_from_slice(&0.0_f32.to_le_bytes());
        buf.extend_from_slice(&0.5_f32.to_le_bytes());
        buf.extend_from_slice(&1.0_f32.to_le_bytes());

        let idx = BinaryExpressionIndex::parse(&buf).unwrap();
        assert_eq!(idx.timbre_model_count, 1);
        assert_eq!(idx.vibrato_group_count, 1);
        assert_eq!(idx.env_curves.len(), 1);
        assert!((idx.env_curves[0].eval(0.5) - 0.75).abs() < 1e-5);
    }
}
