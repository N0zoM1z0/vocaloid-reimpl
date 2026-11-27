#!/usr/bin/env python3
"""Differential G2P parity verifier: Rust `v3-g2p` vs real Yamaha `g2pa3_JPN.dll`.

Runs a comprehensive corpus of 230+ Japanese hiragana, katakana, digraph, special, and romaji
lyric tokens through both `oracle_probe.exe --test-g2p` (real 32-bit `g2pa3_JPN.dll`) and
`v3-reimpl g2p`, asserting 100% exact phoneme parity.
"""

import argparse
import subprocess
import sys
import tempfile
from pathlib import Path

DEFAULT_RUNTIME_WIN = r"D:\Vocaloid\Vocaloid3FE - for - reimpl"

CORPUS = [
    # Vowels & specials
    "あ", "い", "う", "え", "お", "ぁ", "ぃ", "ぅ", "ぇ", "ぉ", "ん", "っ", "ー", "-",
    # Basic hiragana
    "か", "き", "く", "け", "こ", "が", "ぎ", "ぐ", "げ", "ご",
    "さ", "し", "す", "せ", "そ", "ざ", "じ", "ず", "ぜ", "ぞ",
    "た", "ち", "つ", "て", "と", "だ", "ぢ", "づ", "で", "ど",
    "な", "に", "ぬ", "ね", "の",
    "は", "ひ", "ふ", "へ", "ほ", "ば", "び", "ぶ", "べ", "ぼ", "ぱ", "ぴ", "ぷ", "ぺ", "ぽ",
    "ま", "み", "む", "め", "も",
    "や", "ゆ", "よ", "ゃ", "ゅ", "ょ", "ら", "り", "る", "れ", "ろ", "わ", "ゎ", "ゐ", "ゑ", "を",
    # Digraphs & extended kana
    "いぇ", "うぃ", "うぇ", "うぉ", "ゔ",
    "きゃ", "きゅ", "きぇ", "きょ", "ぎゃ", "ぎゅ", "ぎぇ", "ぎょ",
    "しゃ", "しゅ", "しぇ", "しょ", "すぃ", "じゃ", "じゅ", "じぇ", "じょ", "ずぃ",
    "ちゃ", "ちゅ", "ちぇ", "ちょ", "てぃ", "とぅ", "てゅ", "つぁ", "つぃ", "つぇ", "つぉ",
    "でぃ", "どぅ", "でゅ",
    "にゃ", "にゅ", "にぇ", "にょ",
    "ひゃ", "ひゅ", "ひぇ", "ひょ", "ふぁ", "ふぃ", "ふぇ", "ふぉ", "ふゅ",
    "びゃ", "びゅ", "びぇ", "びょ", "ぴゃ", "ぴゅ", "ぴぇ", "ぴょ",
    "みゃ", "みゅ", "みぇ", "みょ",
    "りゃ", "りゅ", "りぇ", "りょ",
    # Katakana coverage
    "ア", "イ", "ウ", "エ", "オ", "カ", "キ", "ク", "ケ", "コ", "サ", "シ", "ス", "セ", "ソ",
    "タ", "チ", "ツ", "テ", "ト", "ナ", "ニ", "ヌ", "ネ", "ノ", "ハ", "ヒ", "フ", "ヘ", "ホ",
    "マ", "ミ", "ム", "メ", "モ", "ヤ", "ユ", "ヨ", "ラ", "リ", "ル", "レ", "ロ", "ワ", "ヲ", "ン", "ッ", "ヴ",
    "キャ", "シャ", "チャ", "ニャ", "ヒャ", "ミャ", "リャ", "ティ", "ディ", "ファ", "フィ", "フェ", "フォ", "フュ",
    # Romaji coverage
    "a", "i", "u", "e", "o", "n",
    "ka", "ki", "ku", "ke", "ko", "ga", "gi", "gu", "ge", "go",
    "sa", "shi", "si", "su", "se", "so", "za", "ji", "zi", "zu", "ze", "zo",
    "ta", "chi", "ti", "tsu", "tu", "te", "to", "da", "di", "du", "de", "do",
    "na", "ni", "nu", "ne", "no", "ha", "hi", "fu", "he", "ho",
    "fa", "fi", "fe", "fo", "fyu",
    "ba", "bi", "bu", "be", "bo", "pa", "pi", "pu", "pe", "po",
    "ma", "mi", "mu", "me", "mo", "ya", "yu", "ye", "yo",
    "ra", "ri", "ru", "re", "ro", "wa", "wi", "we", "wo",
    "kya", "kyu", "kyo", "sha", "shu", "she", "sho", "cha", "chu", "che", "cho",
    "ja", "ju", "je", "jo", "nya", "nyu", "nyo", "hya", "hyu", "hyo", "rya", "ryu", "ryo",
]


def main() -> int:
    parser = argparse.ArgumentParser(description="Differential G2P parity test vs real g2pa3_JPN.dll")
    parser.add_argument("--bin", default="target/release/v3-reimpl", help="Path to v3-reimpl binary")
    parser.add_argument("--oracle", default="build/oracle/oracle_probe.exe", help="Path to 32-bit oracle_probe.exe")
    parser.add_argument("--runtime", default=DEFAULT_RUNTIME_WIN, help="Windows path to Vocaloid3FE directory")
    args = parser.parse_args()

    with tempfile.TemporaryDirectory(prefix="v3_g2p_") as td:
        corpus_file = Path(td) / "corpus.txt"
        corpus_file.write_text("\n".join(CORPUS) + "\n", encoding="utf-8")
        corpus_win = subprocess.check_output(["wslpath", "-w", str(corpus_file)], text=True).strip()

        oracle_raw = subprocess.check_output(
            [args.oracle, "--test-g2p", args.runtime, corpus_win],
            stdin=subprocess.DEVNULL,
            timeout=20,
            text=True,
        )
        rust_raw = subprocess.check_output(
            [args.bin, "g2p", *CORPUS],
            timeout=20,
            text=True,
        )

    oracle_map = {}
    for ln in oracle_raw.strip().splitlines():
        if "\t" in ln:
            k, v = ln.split("\t", 1)
            oracle_map[k] = v.strip()

    rust_map = {}
    for ln in rust_raw.strip().splitlines():
        if "\t" in ln:
            k, v = ln.split("\t", 1)
            rust_map[k] = v.strip()

    mismatches = []
    for tok in CORPUS:
        ref_ph = oracle_map.get(tok, "<MISSING>")
        cand_ph = rust_map.get(tok, "<MISSING>")
        if ref_ph != cand_ph:
            mismatches.append((tok, ref_ph, cand_ph))

    total = len(CORPUS)
    matched = total - len(mismatches)
    print(f"=== G2P ORACLE PARITY (v3-g2p vs real Yamaha g2pa3_JPN.dll) ===")
    print(f"Matched: {matched}/{total} ({matched * 100.0 / total:.2f}%)")
    if mismatches:
        print("Mismatches:")
        for tok, ref_ph, cand_ph in mismatches[:30]:
            print(f"  {tok:<6} | g2pa3_JPN.dll={ref_ph!r:<12} | v3-g2p={cand_ph!r}")
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
