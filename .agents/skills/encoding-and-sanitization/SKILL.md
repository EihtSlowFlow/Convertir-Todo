---
name: encoding-and-sanitization
description: Use this skill when handling UTF-8/BOM detection, legacy encodings, Unicode NFC normalization, line endings, or PDF text cleanup.
---
# Name: Encoding and Text Sanitization

## Description
Use this skill when decoding raw input bytes, normalizing Unicode and newlines, or cleaning extraction artifacts (ligatures, soft hyphens, non-breaking spaces).

## Universal Rules (Mandatory)
- Decode input bytes deterministically: try strict UTF-8 (stripping optional UTF-8 BOM `\u{FEFF}`) first, then detect legacy encodings (`chardetng` + `encoding_rs`) and record the detected encoding in metadata; never silently drop bytes.
- Normalize internal text to Unicode **NFC** (`unicode-normalization`) and Unix **LF (`\n`)** at the ingestion boundary.
- Strip non-printable control characters (`\x00`–`\x08`, `\x0b`, `\x0e`–`\x1f`) while preserving tabs (`\t`), newlines (`\n`), and mapping `\x0c` to `Block::PageBreak` when appropriate.
- Preserve all Spanish and international Unicode characters (`á, é, í, ó, ú, ñ, ü, ¿, ¡`, CJK, symbols) without ASCII transliteration unless explicitly requested.
- Ensure every normalization pass is idempotent (`normalize(normalize(x)) == normalize(x)`).

## Guidelines & Patterns
- Expand PDF ligatures (`ﬁ` -> `fi`, `ﬂ` -> `fl`, `ﬀ` -> `ff`) in prose blocks while leaving `CodeBlock` contents untouched.
- Replace non-breaking spaces (`\u{00A0}`) and zero-width spaces (`\u{200B}`) inside prose paragraphs during PDF extraction cleanup.

## Code Example (Minimal and Atomic)
```rust
use unicode_normalization::UnicodeNormalization;

pub fn normalize_utf8_text(raw: &str) -> String {
    let without_bom = raw.strip_prefix('\u{FEFF}').unwrap_or(raw);
    without_bom
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .nfc()
        .collect()
}
```
