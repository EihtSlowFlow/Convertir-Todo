use chardetng::EncodingDetector;
use encoding_rs::UTF_8;
use unicode_normalization::UnicodeNormalization;

/// Result of deterministic byte decoding and Unicode normalization.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedText {
    pub text: String,
    pub encoding: String,
    pub warnings: Vec<String>,
}

/// Decodes raw bytes deterministically:
/// 1. Strict UTF-8 (stripping optional UTF-8 BOM `\u{FEFF}`) first.
/// 2. Legacy encoding detection via `chardetng` + `encoding_rs` otherwise.
/// 3. Unicode NFC normalization, Unix LF (`\n`), and control-character sanitization.
pub fn decode_bytes(raw: &[u8]) -> DecodedText {
    let mut warnings = Vec::new();

    if let Ok(utf8) = std::str::from_utf8(raw) {
        let had_bom = utf8.starts_with('\u{FEFF}');
        let encoding = if had_bom {
            "UTF-8-BOM".to_string()
        } else {
            "UTF-8".to_string()
        };
        return DecodedText {
            text: normalize_utf8_text(utf8),
            encoding,
            warnings,
        };
    }

    if let Some((enc, bom_len)) = encoding_rs::Encoding::for_bom(raw) {
        let slice = raw.get(bom_len..).unwrap_or_default();
        let (decoded, _, had_errors) = enc.decode(slice);
        if had_errors {
            warnings.push(format!(
                "lossy decoding encountered while decoding {} input",
                enc.name()
            ));
        }
        return DecodedText {
            text: normalize_utf8_text(&decoded),
            encoding: enc.name().to_string(),
            warnings,
        };
    }

    let mut detector = EncodingDetector::new();
    detector.feed(raw, true);
    let guessed = detector.guess(None, true);
    let (decoded, actual_enc, had_errors) = guessed.decode(raw);
    if actual_enc != UTF_8 {
        warnings.push(format!(
            "decoded non-UTF-8 input using detected encoding {}",
            actual_enc.name()
        ));
    }
    if had_errors {
        warnings.push(format!(
            "replacement characters emitted while decoding {} input",
            actual_enc.name()
        ));
    }

    DecodedText {
        text: normalize_utf8_text(&decoded),
        encoding: actual_enc.name().to_string(),
        warnings,
    }
}

/// Normalizes a UTF-8 string idempotently:
/// - strips leading BOM (`\u{FEFF}`)
/// - converts CRLF and CR line endings to LF (`\n`)
/// - removes non-printable ASCII control characters while preserving `\t`, `\n`, and `\x0c`
/// - converts Unicode sequences to canonical composed form (NFC)
pub fn normalize_utf8_text(raw: &str) -> String {
    let without_bom = raw.strip_prefix('\u{FEFF}').unwrap_or(raw);
    let normalized_newlines = without_bom.replace("\r\n", "\n").replace('\r', "\n");
    normalized_newlines
        .chars()
        .filter(|&ch| is_allowed_text_char(ch))
        .nfc()
        .collect()
}

/// Strips non-printable ASCII control bytes except `\t` (0x09), `\n` (0x0A), and `\x0c` (0x0C).
fn is_allowed_text_char(ch: char) -> bool {
    let code = ch as u32;
    if code <= 0x1F {
        matches!(ch, '\t' | '\n' | '\x0c')
    } else {
        code != 0x7F
    }
}

/// Expands common typographic ligatures and cleans invisible extraction artifacts in prose text.
/// Never apply this to `CodeBlock` or `Inline::Code` contents.
pub fn clean_prose_artifacts(text: &str) -> String {
    let replaced = text
        .replace('\u{FB00}', "ff")
        .replace('\u{FB01}', "fi")
        .replace('\u{FB02}', "fl")
        .replace('\u{FB03}', "ffi")
        .replace('\u{FB04}', "ffl")
        .replace(['\u{FB05}', '\u{FB06}'], "st")
        .replace('\u{00A0}', " ")
        .replace(['\u{200B}', '\u{00AD}'], "");
    normalize_utf8_text(&replaced)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_utf8_is_idempotent_and_preserves_spanish_nfc() {
        // Decomposed "e\u{0301}" + "n\u{0303}" with BOM, CRLF, and control chars.
        let input = "\u{FEFF}Informacio\u{0301}n espan\u{0303}ola\r\n¿Co\u{0301}mo esta\u{0301}?\x00\x07\tOK\x0c";
        let once = normalize_utf8_text(input);
        let twice = normalize_utf8_text(&once);
        assert_eq!(once, twice);
        assert_eq!(once, "Información española\n¿Cómo está?\tOK\x0c");
    }

    #[test]
    fn decode_bytes_handles_windows_1252_spanish_text() {
        // "Año nuevo: acción rápida" encoded in ISO-8859-1 / windows-1252.
        let latin1: Vec<u8> = vec![
            b'A', 0xF1, b'o', b' ', b'n', b'u', b'e', b'v', b'o', b':', b' ', b'a', b'c', b'c',
            b'i', 0xF3, b'n', b' ', b'r', 0xE1, b'p', b'i', b'd', b'a',
        ];
        let decoded = decode_bytes(&latin1);
        assert_eq!(decoded.text, "Año nuevo: acción rápida");
        assert_ne!(decoded.encoding, "UTF-8");
        assert!(!decoded.warnings.is_empty());
    }

    #[test]
    fn clean_prose_artifacts_expands_ligatures_and_nbsp() {
        let cleaned = clean_prose_artifacts("o\u{FB03}ce\u{00A0}\u{FB01}le\u{200B}s");
        assert_eq!(cleaned, "office files");
    }
}
