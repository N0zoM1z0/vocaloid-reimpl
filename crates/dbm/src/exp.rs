//! Clean-room parser for VOCALOID3 expression databases (`vexp1.ved` + `*.aic` vibrato presets).
//!
//! `.ved` files use the same XOR `0x1a` byte obfuscation (for bytes `> 0x20`) as `.vvd` files.
//! `.aic` files are plain-text INI definitions specifying vibrato length, depth, and rate curves.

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

/// Catalog of parsed expression presets from an `expdbdir` directory.
#[derive(Debug, Clone, Default)]
pub struct ExpressionCatalog {
    pub exp_db_name: String,
    pub vibratos: HashMap<u8, VibratoPreset>,
}

impl ExpressionCatalog {
    /// Load `vexp1.ved` and its sibling `vexp1/*.aic` files from an `expdbdir` root directory.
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
}
