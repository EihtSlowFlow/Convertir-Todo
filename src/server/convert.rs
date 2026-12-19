use std::sync::Arc;

use axum::{
    Json,
    body::Body,
    extract::{Multipart, State},
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
use serde::Serialize;

use crate::error::AppError;
use crate::pipeline::{
    ConversionOptions, FormatCapability, LineEnding, TxtLinkStyle, TypstProfile,
    build_download_filename,
};
use crate::server::AppState;

#[derive(Debug, Serialize)]
pub struct FormatsResponse {
    pub formats: Vec<FormatCapability>,
}

/// Lists all registered formats and live tool availability from `FormatRegistry`.
pub async fn formats_handler(State(state): State<Arc<AppState>>) -> Json<FormatsResponse> {
    Json(FormatsResponse {
        formats: state.registry.capabilities().to_vec(),
    })
}

#[derive(Debug, Serialize)]
struct ConvertJsonEnvelope {
    source_format: String,
    target_format: String,
    mime_type: &'static str,
    filename: String,
    warnings: Vec<String>,
    content_base64: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    text_preview: Option<String>,
}

/// Handles `POST /api/convert` via `multipart/form-data`.
/// Offloads all document parsing and rendering to `tokio::task::spawn_blocking`.
pub async fn convert_handler(
    State(state): State<Arc<AppState>>,
    mut multipart: Multipart,
) -> Result<Response, AppError> {
    let mut file_bytes: Option<Vec<u8>> = None;
    let mut filename: Option<String> = None;
    let mut text_input: Option<String> = None;
    let mut source_format: Option<String> = None;
    let mut target_format: Option<String> = None;
    let mut response_mode = String::from("download");
    let mut options = ConversionOptions::default();

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|err| AppError::BadRequest(format!("malformed multipart field: {err}")))?
    {
        let field_name = field.name().unwrap_or_default().to_string();
        match field_name.as_str() {
            "file" => {
                if let Some(name) = field.file_name() {
                    filename = Some(name.to_string());
                }
                let bytes = field
                    .bytes()
                    .await
                    .map_err(|err| AppError::BadRequest(format!("failed reading file upload: {err}")))?;
                if bytes.len() > state.max_upload_bytes {
                    return Err(AppError::InputTooLarge {
                        limit: state.max_upload_bytes,
                    });
                }
                file_bytes = Some(bytes.to_vec());
            }
            "text" => {
                let text = field
                    .text()
                    .await
                    .map_err(|err| AppError::BadRequest(format!("invalid UTF-8 text field: {err}")))?;
                if text.len() > state.max_upload_bytes {
                    return Err(AppError::InputTooLarge {
                        limit: state.max_upload_bytes,
                    });
                }
                text_input = Some(text);
            }
            "source_format" => {
                let val = field.text().await.map_err(|err| {
                    AppError::BadRequest(format!("invalid source_format field: {err}"))
                })?;
                if !val.trim().is_empty() {
                    source_format = Some(val);
                }
            }
            "target_format" => {
                let val = field.text().await.map_err(|err| {
                    AppError::BadRequest(format!("invalid target_format field: {err}"))
                })?;
                if !val.trim().is_empty() {
                    target_format = Some(val);
                }
            }
            "max_width" => {
                let val = field
                    .text()
                    .await
                    .map_err(|err| AppError::BadRequest(format!("invalid max_width: {err}")))?;
                if !val.trim().is_empty() {
                    let parsed = val.trim().parse::<usize>().map_err(|_| {
                        AppError::BadRequest(format!("max_width must be an integer: {val}"))
                    })?;
                    options.txt_docs.max_width = parsed.clamp(24, 240);
                }
            }
            "link_style" => {
                let val = field
                    .text()
                    .await
                    .map_err(|err| AppError::BadRequest(format!("invalid link_style: {err}")))?;
                match val.trim().to_ascii_lowercase().as_str() {
                    "" | "inline" => options.txt_docs.link_style = TxtLinkStyle::Inline,
                    "footnotes" => options.txt_docs.link_style = TxtLinkStyle::Footnotes,
                    other => {
                        return Err(AppError::BadRequest(format!(
                            "unknown link_style '{other}' (expected 'inline' or 'footnotes')"
                        )));
                    }
                }
            }
            "line_ending" => {
                let val = field
                    .text()
                    .await
                    .map_err(|err| AppError::BadRequest(format!("invalid line_ending: {err}")))?;
                let ending = match val.trim().to_ascii_lowercase().as_str() {
                    "" | "lf" => LineEnding::Lf,
                    "crlf" => LineEnding::Crlf,
                    other => {
                        return Err(AppError::BadRequest(format!(
                            "unknown line_ending '{other}' (expected 'lf' or 'crlf')"
                        )));
                    }
                };
                options.line_ending = ending;
                options.txt_docs.line_ending = ending;
                options.markdown.line_ending = ending;
            }
            "include_frontmatter" => {
                let val = field.text().await.map_err(|err| {
                    AppError::BadRequest(format!("invalid include_frontmatter: {err}"))
                })?;
                options.markdown.include_frontmatter =
                    !matches!(val.trim().to_ascii_lowercase().as_str(), "false" | "0" | "no");
            }
            "profile" => {
                let val = field
                    .text()
                    .await
                    .map_err(|err| AppError::BadRequest(format!("invalid profile: {err}")))?;
                options.typst_pdf.profile = match val.trim().to_ascii_lowercase().as_str() {
                    "" | "clean-doc" | "clean_doc" => TypstProfile::CleanDoc,
                    "compact" => TypstProfile::Compact,
                    "academic" => TypstProfile::Academic,
                    other => {
                        return Err(AppError::BadRequest(format!(
                            "unknown typst profile '{other}' (expected 'clean-doc', 'compact', or 'academic')"
                        )));
                    }
                };
            }
            "ocr" => {
                let val = field
                    .text()
                    .await
                    .map_err(|err| AppError::BadRequest(format!("invalid ocr field: {err}")))?;
                options.pdf_extract.enable_ocr_fallback =
                    !matches!(val.trim().to_ascii_lowercase().as_str(), "false" | "0" | "no");
            }
            "ocr_languages" => {
                let val = field.text().await.map_err(|err| {
                    AppError::BadRequest(format!("invalid ocr_languages field: {err}"))
                })?;
                if !val.trim().is_empty() {
                    options.pdf_extract.ocr_languages = val.trim().to_string();
                }
            }
            "response_mode" => {
                let val = field.text().await.map_err(|err| {
                    AppError::BadRequest(format!("invalid response_mode field: {err}"))
                })?;
                if !val.trim().is_empty() {
                    response_mode = val.trim().to_ascii_lowercase();
                }
            }
            _ => {}
        }
    }

    let target = target_format
        .ok_or_else(|| AppError::BadRequest("missing required 'target_format' field".to_string()))?;

    let payload = match (file_bytes, text_input) {
        (Some(bytes), _) => bytes,
        (None, Some(text)) => {
            if source_format.is_none() {
                source_format = Some("md".to_string());
            }
            text.into_bytes()
        }
        (None, None) => {
            return Err(AppError::BadRequest(
                "request must provide either a 'file' upload or 'text' field".to_string(),
            ));
        }
    };

    if payload.is_empty() {
        return Err(AppError::InvalidDocument("input document is empty".to_string()));
    }

    let registry = Arc::clone(&state.registry);
    let fname_clone = filename.clone();
    let result = tokio::task::spawn_blocking(move || {
        registry.convert(
            &payload,
            source_format.as_deref(),
            &target,
            fname_clone.as_deref(),
            &options,
        )
    })
    .await
    .map_err(|err| AppError::Internal(format!("worker task panicked: {err}")))?
    .map_err(AppError::from)?;

    let download_name = build_download_filename(filename.as_deref(), result.file_extension);

    if response_mode == "json" {
        let text_preview = if result.mime_type.starts_with("text/") {
            String::from_utf8(result.bytes.clone()).ok()
        } else {
            None
        };
        let envelope = ConvertJsonEnvelope {
            source_format: result.source_format,
            target_format: result.target_format,
            mime_type: result.mime_type,
            filename: download_name,
            warnings: result.warnings,
            content_base64: BASE64_STANDARD.encode(&result.bytes),
            text_preview,
        };
        return Ok((StatusCode::OK, Json(envelope)).into_response());
    }

    let mut headers = HeaderMap::new();
    if let Ok(ct) = HeaderValue::from_str(result.mime_type) {
        headers.insert(header::CONTENT_TYPE, ct);
    }
    if let Ok(cd) = HeaderValue::from_str(&format!("attachment; filename=\"{download_name}\"")) {
        headers.insert(header::CONTENT_DISPOSITION, cd);
    }
    if let Ok(sf) = HeaderValue::from_str(&result.source_format) {
        headers.insert(HeaderName::from_static("x-source-format"), sf);
    }
    if let Ok(tf) = HeaderValue::from_str(&result.target_format) {
        headers.insert(HeaderName::from_static("x-target-format"), tf);
    }
    if let Ok(warn_json) = serde_json::to_string(&result.warnings)
        && let Ok(hv) = HeaderValue::from_str(&warn_json)
    {
        headers.insert(HeaderName::from_static("x-conversion-warnings"), hv);
    }

    Ok((StatusCode::OK, headers, Body::from(result.bytes)).into_response())
}
