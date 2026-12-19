use std::io::{Cursor, Read};

use zip::ZipArchive;

use crate::pipeline::ConversionError;

/// Maximum number of archive entries allowed inside a ZIP-based office document (DOCX/ODT).
pub const MAX_ZIP_ENTRIES: usize = 2_000;

/// Maximum uncompressed size of any single ZIP archive entry (32 MiB).
pub const MAX_ZIP_ENTRY_BYTES: u64 = 32 * 1024 * 1024;

/// Maximum cumulative uncompressed bytes across all entries in a ZIP container (64 MiB).
pub const MAX_ZIP_TOTAL_BYTES: u64 = 64 * 1024 * 1024;

/// Maximum compression expansion ratio permitted on large archive entries (> 512 KiB uncompressed).
pub const MAX_ZIP_RATIO: u64 = 120;

/// Validated container kind discovered via structural ZIP inspection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZipOfficeKind {
    Docx,
    Odt,
    OtherZip,
}

/// Validates a ZIP container against zip-bombs, archive path traversal, and corrupt structure,
/// and identifies whether it is a valid DOCX or ODT archive.
pub fn validate_zip_container(bytes: &[u8]) -> Result<ZipOfficeKind, ConversionError> {
    let reader = Cursor::new(bytes);
    let mut archive = ZipArchive::new(reader).map_err(|err| {
        ConversionError::InvalidInput(format!("invalid ZIP container structure: {err}"))
    })?;

    let entry_count = archive.len();
    if entry_count > MAX_ZIP_ENTRIES {
        return Err(ConversionError::InvalidInput(format!(
            "ZIP archive exceeds maximum entry count of {MAX_ZIP_ENTRIES} (got {entry_count})"
        )));
    }

    let mut total_uncompressed: u64 = 0;
    let mut has_content_types = false;
    let mut has_word_document = false;
    let mut has_odt_mimetype = false;
    let mut has_odt_content = false;

    for idx in 0..entry_count {
        let mut entry = archive.by_index(idx).map_err(|err| {
            ConversionError::InvalidInput(format!("corrupt ZIP entry #{idx}: {err}"))
        })?;
        let name = entry.name().to_string();

        if is_unsafe_archive_member_path(&name) {
            return Err(ConversionError::InvalidInput(format!(
                "unsafe path traversal member in ZIP archive: '{name}'"
            )));
        }

        let declared_size = entry.size();
        let compressed_size = entry.compressed_size();

        if declared_size > MAX_ZIP_ENTRY_BYTES {
            return Err(ConversionError::InvalidInput(format!(
                "ZIP entry '{name}' exceeds maximum uncompressed limit of {MAX_ZIP_ENTRY_BYTES} bytes"
            )));
        }
        if declared_size > 512 * 1024
            && compressed_size > 0
            && (declared_size / compressed_size) > MAX_ZIP_RATIO
        {
            return Err(ConversionError::InvalidInput(format!(
                "ZIP entry '{name}' rejected due to suspicious zip-bomb compression ratio"
            )));
        }

        // Stream-count actual decompressed bytes (never trust declared ZIP header sizes alone).
        let remaining_budget = MAX_ZIP_TOTAL_BYTES.saturating_sub(total_uncompressed);
        let entry_cap = MAX_ZIP_ENTRY_BYTES.min(remaining_budget);
        let mut actual_size: u64 = 0;
        let mut mimetype_buf = Vec::new();
        let mut buf = [0u8; 8192];

        loop {
            let n = entry.read(&mut buf).map_err(|err| {
                ConversionError::InvalidInput(format!("failed decompressing ZIP entry '{name}': {err}"))
            })?;
            if n == 0 {
                break;
            }
            actual_size = actual_size.saturating_add(n as u64);
            if actual_size > entry_cap {
                return Err(ConversionError::InvalidInput(format!(
                    "ZIP archive exceeds maximum safe decompressed limit of {MAX_ZIP_TOTAL_BYTES} bytes"
                )));
            }
            if name == "mimetype" && mimetype_buf.len() < 128 {
                let take = n.min(128 - mimetype_buf.len());
                mimetype_buf.extend_from_slice(&buf[..take]);
            }
        }

        if actual_size > 512 * 1024
            && compressed_size > 0
            && (actual_size / compressed_size) > MAX_ZIP_RATIO
        {
            return Err(ConversionError::InvalidInput(format!(
                "ZIP entry '{name}' rejected due to zip-bomb expansion ratio"
            )));
        }

        total_uncompressed = total_uncompressed.saturating_add(actual_size);
        if total_uncompressed > MAX_ZIP_TOTAL_BYTES {
            return Err(ConversionError::InvalidInput(format!(
                "ZIP archive exceeds maximum total decompressed size of {MAX_ZIP_TOTAL_BYTES} bytes"
            )));
        }

        if name == "[Content_Types].xml" {
            has_content_types = true;
        } else if name == "word/document.xml" {
            has_word_document = true;
        } else if name == "content.xml" {
            has_odt_content = true;
        } else if name == "mimetype" {
            let mime = String::from_utf8_lossy(&mimetype_buf);
            if mime.trim() == "application/vnd.oasis.opendocument.text" {
                has_odt_mimetype = true;
            }
        }
    }

    if has_content_types && has_word_document {
        Ok(ZipOfficeKind::Docx)
    } else if has_odt_mimetype || has_odt_content {
        Ok(ZipOfficeKind::Odt)
    } else {
        Ok(ZipOfficeKind::OtherZip)
    }
}

/// Rejects absolute paths, Windows drive letters, backslashes, or `..` traversal in ZIP members.
pub fn is_unsafe_archive_member_path(name: &str) -> bool {
    if name.starts_with('/') || name.starts_with('\\') || name.contains('\\') || name.contains('\0') {
        return true;
    }
    if name.len() >= 2 && name.as_bytes()[1] == b':' {
        return true;
    }
    name.split('/').any(|part| part == "..")
}

/// Deterministic magic-byte & structural format sniffer powered by `infer` plus container checks.
pub fn sniff_format_from_bytes(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"%PDF-") {
        return Some("pdf");
    }
    if bytes.starts_with(b"{\\rtf") {
        return Some("rtf");
    }

    if let Some(kind) = infer::get(bytes) {
        match kind.mime_type() {
            "application/pdf" => return Some("pdf"),
            "application/rtf" => return Some("rtf"),
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => {
                return Some("docx");
            }
            "application/vnd.oasis.opendocument.text" => return Some("odt"),
            "application/zip" => {
                if let Ok(zip_kind) = validate_zip_container(bytes) {
                    return match zip_kind {
                        ZipOfficeKind::Docx => Some("docx"),
                        ZipOfficeKind::Odt => Some("odt"),
                        ZipOfficeKind::OtherZip => None,
                    };
                }
                return None;
            }
            "text/html" => return Some("html"),
            _ => {}
        }
    }

    // Fallback structural HTML check (handling UTF-8 BOM and leading whitespace).
    let stripped = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let trimmed = stripped
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .and_then(|idx| stripped.get(idx..))
        .unwrap_or_default();
    let prefix: Vec<u8> = trimmed
        .iter()
        .take(40)
        .map(u8::to_ascii_lowercase)
        .collect();
    if prefix.starts_with(b"<!doctype html") || prefix.starts_with(b"<html") {
        return Some("html");
    }

    None
}

