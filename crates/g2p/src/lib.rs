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

/// Full VOCALOID3 Japanese kana (hiragana & katakana, including digraphs) phoneme mapper.
///
/// Covers standard Japanese X-SAMPA symbols used by VOCALOID3 Japanese voicebanks
/// (`a i M e o`, flap `4`/`4'`, palatalized consonants `k' g' s' S tS ts dZ dz N\ J m' p' b' C p\`).
#[derive(Debug, Default, Clone, Copy)]
pub struct JapanesePhonemizer;

impl JapanesePhonemizer {
    /// Normalize katakana (U+30A1..=U+30F6) to hiragana (U+3041..=U+3096) for unified lookup.
    fn to_hiragana(input: &str) -> String {
        input
            .trim()
            .chars()
            .map(|c| {
                let cp = c as u32;
                if (0x30A1..=0x30F6).contains(&cp) {
                    char::from_u32(cp - 0x60).unwrap_or(c)
                } else {
                    c
                }
            })
            .collect()
    }
}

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
        let hira = Self::to_hiragana(lyric);
        let mapped = match hira.as_str() {
            // Vowels & melisma
            "あ" | "ぁ" => "a",
            "い" | "ぃ" => "i",
            "う" | "ぅ" => "M",
            "え" | "ぇ" => "e",
            "お" | "ぉ" => "o",
            "-" | "ー" => "-",
            "ん" => "N\\",
            "っ" => "Sil",

            // K / G rows
            "か" => "k a",
            "き" => "k' i",
            "く" => "k M",
            "け" => "k e",
            "こ" => "k o",
            "きゃ" => "k' a",
            "きゅ" => "k' M",
            "きょ" => "k' o",
            "が" => "g a",
            "ぎ" => "g' i",
            "ぐ" => "g M",
            "げ" => "g e",
            "ご" => "g o",
            "ぎゃ" => "g' a",
            "ぎゅ" => "g' M",
            "ぎょ" => "g' o",

            // S / Z rows
            "さ" => "s a",
            "し" => "S i",
            "す" => "s M",
            "せ" => "s e",
            "そ" => "s o",
            "しゃ" => "S a",
            "しゅ" => "S M",
            "しぇ" => "S e",
            "しょ" => "S o",
            "ざ" => "dz a",
            "じ" | "ぢ" => "dZ i",
            "ず" | "づ" => "dz M",
            "ぜ" => "dz e",
            "ぞ" => "dz o",
            "じゃ" | "ぢゃ" => "dZ a",
            "じゅ" | "ぢゅ" => "dZ M",
            "じぇ" => "dZ e",
            "じょ" | "ぢょ" => "dZ o",

            // T / D rows
            "た" => "t a",
            "ち" => "tS i",
            "つ" => "ts M",
            "て" => "t e",
            "と" => "t o",
            "ちゃ" => "tS a",
            "ちゅ" => "tS M",
            "ちぇ" => "tS e",
            "ちょ" => "tS o",
            "てぃ" => "t' i",
            "とぅ" => "t M",
            "つぁ" => "ts a",
            "つぃ" => "ts i",
            "つぇ" => "ts e",
            "つぉ" => "ts o",
            "だ" => "d a",
            "で" => "d e",
            "ど" => "d o",
            "でぃ" => "d' i",
            "どぅ" => "d M",

            // N row
            "な" => "n a",
            "に" => "J i",
            "ぬ" => "n M",
            "ね" => "n e",
            "の" => "n o",
            "にゃ" => "J a",
            "にゅ" => "J M",
            "にょ" => "J o",

            // H / B / P rows
            "は" => "h a",
            "ひ" => "C i",
            "ふ" => "p\\ M",
            "へ" => "h e",
            "ほ" => "h o",
            "ひゃ" => "C a",
            "ひゅ" => "C M",
            "ひょ" => "C o",
            "ふぁ" => "p\\ a",
            "ふぃ" => "p\\' i",
            "ふぇ" => "p\\ e",
            "ふぉ" => "p\\ o",
            "ば" => "b a",
            "び" => "b' i",
            "ぶ" => "b M",
            "べ" => "b e",
            "ぼ" => "b o",
            "びゃ" => "b' a",
            "びゅ" => "b' M",
            "びょ" => "b' o",
            "ぱ" => "p a",
            "ぴ" => "p' i",
            "ぷ" => "p M",
            "ぺ" => "p e",
            "ぽ" => "p o",
            "ぴゃ" => "p' a",
            "ぴゅ" => "p' M",
            "ぴょ" => "p' o",

            // M row
            "ま" => "m a",
            "み" => "m' i",
            "む" => "m M",
            "め" => "m e",
            "も" => "m o",
            "みゃ" => "m' a",
            "みゅ" => "m' M",
            "みょ" => "m' o",

            // Y / R / W rows
            "や" | "ゃ" => "j a",
            "ゆ" | "ゅ" => "j M",
            "よ" | "ょ" => "j o",
            "ら" => "4 a",
            "り" => "4' i",
            "る" => "4 M",
            "れ" => "4 e",
            "ろ" => "4 o",
            "りゃ" => "4' a",
            "りゅ" => "4' M",
            "りょ" => "4' o",
            "わ" | "ゎ" => "w a",
            "ゐ" | "うぃ" => "w i",
            "ゑ" | "うぇ" => "w e",
            "を" | "うぉ" => "w o",
            "ゔ" => "b M",
            "ゔぁ" => "b a",
            "ゔぃ" => "b' i",
            "ゔぇ" => "b e",
            "ゔぉ" => "b o",
            _ => return None,
        };
        Some(mapped.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_hiragana_katakana_and_digraphs() {
        let g2p = JapanesePhonemizer;
        assert_eq!(g2p.lyric_to_phoneme("ら").as_deref(), Some("4 a"));
        assert_eq!(g2p.lyric_to_phoneme("ラ").as_deref(), Some("4 a"));
        assert_eq!(g2p.lyric_to_phoneme("しゃ").as_deref(), Some("S a"));
        assert_eq!(g2p.lyric_to_phoneme("ツ").as_deref(), Some("ts M"));
        assert_eq!(g2p.lyric_to_phoneme("ふぁ").as_deref(), Some("p\\ a"));
        assert_eq!(g2p.lyric_to_phoneme("ん").as_deref(), Some("N\\"));
        assert_eq!(g2p.lyric_to_phoneme("ー").as_deref(), Some("-"));
    }
}
