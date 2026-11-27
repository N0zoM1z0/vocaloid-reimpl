//! Clean-room grapheme-to-phoneme (G2P) conversion.
//!
//! Mirrors the role of `g2pa3_JPN.dll` (and later `ENG`/`CHS`/`KOR`/`ESP`).

/// Supported VOCALOID3 phonetic language backends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Language {
    Japanese,
    English,
    Chinese,
    Korean,
    Spanish,
}

/// Convert a lyric token into a VOCALOID3 phoneme string (space-separated X-SAMPA subset).
pub trait Phonemizer {
    fn language(&self) -> Language;
    fn default_lyric(&self) -> &'static str;
    fn default_phoneme(&self) -> &'static str;
    fn lyric_to_phoneme(&self, lyric: &str) -> Option<String>;
}

/// Initial Japanese kana-to-VOCALOID phoneme mapper.
///
/// Phase 1 expands this against the full table extracted from `g2pa3_JPN.dll` and the
/// VOCALOID3 Japanese phonetic specification (including flap `4`, palatalized glides, and
/// syllabic nasals `N` / `N\` / `m` / `J`).
#[derive(Debug, Default, Clone, Copy)]
pub struct JapanesePhonemizer;

impl Phonemizer for JapanesePhonemizer {
    fn language(&self) -> Language {
        Language::Japanese
    }

    fn default_lyric(&self) -> &'static str {
        "あ"
    }

    fn default_phoneme(&self) -> &'static str {
        "a"
    }

    fn lyric_to_phoneme(&self, lyric: &str) -> Option<String> {
        let mapped = match lyric.trim() {
            "あ" | "ア" => "a",
            "い" | "イ" => "i",
            "う" | "ウ" => "M",
            "え" | "エ" => "e",
            "お" | "オ" => "o",
            "か" | "カ" => "k a",
            "さ" | "サ" => "s a",
            "た" | "タ" => "t a",
            "な" | "ナ" => "n a",
            "は" | "ハ" => "h a",
            "ま" | "マ" => "m a",
            "や" | "ヤ" => "j a",
            "ら" | "ラ" => "4 a",
            "わ" | "ワ" => "w a",
            "ん" | "ン" => "N\\",
            "-" => "-",
            _ => return None,
        };
        Some(mapped.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_japanese_flap_ra() {
        let g2p = JapanesePhonemizer;
        assert_eq!(g2p.lyric_to_phoneme("ら").as_deref(), Some("4 a"));
        assert_eq!(g2p.lyric_to_phoneme("あ").as_deref(), Some("a"));
    }
}
