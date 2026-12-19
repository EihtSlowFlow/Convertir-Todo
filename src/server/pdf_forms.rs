use std::sync::Arc;

use axum::{
    Json,
    body::Body,
    extract::{Multipart, Path, State},
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
use serde::Serialize;

use crate::error::AppError;
use crate::pdf_forms::templates::FormTemplate;
use crate::pdf_forms::{
    PdfFormFillRequest, PdfFormPageInfo, fill_pdf_form, inspect_pdf_form, render_pdf_preview_pages,
};
use crate::pipeline::build_download_filename;
use crate::server::AppState;

/// Handles `POST /api/pdf-forms/inspect`: inspects AcroForm widgets and returns
/// PDFium-rendered PNG previews plus exact PDF-point dimensions per page.
pub async fn inspect_handler(
    State(state): State<Arc<AppState>>,
    mut multipart: Multipart,
) -> Result<Response, AppError> {
    let mut file_bytes: Option<Vec<u8>> = None;
    let mut preview_width: i32 = 1000;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|err| AppError::BadRequest(format!("malformed multipart field: {err}")))?
    {
        match field.name().unwrap_or_default() {
            "file" => {
                let bytes = field.bytes().await.map_err(|err| {
                    AppError::BadRequest(format!("failed reading uploaded PDF: {err}"))
                })?;
                if bytes.len() > state.max_upload_bytes {
                    return Err(AppError::InputTooLarge {
                        limit: state.max_upload_bytes,
                    });
                }
                file_bytes = Some(bytes.to_vec());
            }
            "preview_width" => {
                if let Ok(val) = field.text().await
                    && let Ok(parsed) = val.trim().parse::<i32>()
                {
                    preview_width = parsed.clamp(300, 2000);
                }
            }
            _ => {}
        }
    }

    let pdf_bytes = file_bytes
        .ok_or_else(|| AppError::BadRequest("missing required PDF 'file' upload".to_string()))?;

    let inspect_result = tokio::task::spawn_blocking(move || {
        inspect_pdf_form(&pdf_bytes, preview_width)
    })
    .await
    .map_err(|err| AppError::Internal(format!("inspect task panicked: {err}")))?
    .map_err(AppError::from)?;

    Ok((StatusCode::OK, Json(inspect_result)).into_response())
}

#[derive(Debug, Serialize)]
struct FillPreviewResponse {
    filename: String,
    acro_fields_updated: usize,
    overlays_stamped: usize,
    flattened: bool,
    warnings: Vec<String>,
    pages: Vec<PdfFormPageInfo>,
    pdf_base64: String,
}

/// Handles `POST /api/pdf-forms/fill`: fills AcroForm fields and/or stamps exact `(x, y)`
/// overlays directly onto the original PDF with zero layout shift.
pub async fn fill_handler(
    State(state): State<Arc<AppState>>,
    mut multipart: Multipart,
) -> Result<Response, AppError> {
    let mut file_bytes: Option<Vec<u8>> = None;
    let mut filename: Option<String> = None;
    let mut payload_json: Option<String> = None;
    let mut response_mode = String::from("download");
    let mut preview_width: i32 = 1000;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|err| AppError::BadRequest(format!("malformed multipart field: {err}")))?
    {
        match field.name().unwrap_or_default() {
            "file" => {
                if let Some(name) = field.file_name() {
                    filename = Some(name.to_string());
                }
                let bytes = field.bytes().await.map_err(|err| {
                    AppError::BadRequest(format!("failed reading uploaded PDF: {err}"))
                })?;
                if bytes.len() > state.max_upload_bytes {
                    return Err(AppError::InputTooLarge {
                        limit: state.max_upload_bytes,
                    });
                }
                file_bytes = Some(bytes.to_vec());
            }
            "payload" => {
                let text = field.text().await.map_err(|err| {
                    AppError::BadRequest(format!("invalid UTF-8 payload JSON: {err}"))
                })?;
                payload_json = Some(text);
            }
            "response_mode" => {
                if let Ok(val) = field.text().await
                    && !val.trim().is_empty()
                {
                    response_mode = val.trim().to_ascii_lowercase();
                }
            }
            "preview_width" => {
                if let Ok(val) = field.text().await
                    && let Ok(parsed) = val.trim().parse::<i32>()
                {
                    preview_width = parsed.clamp(300, 2000);
                }
            }
            _ => {}
        }
    }

    let pdf_bytes = file_bytes
        .ok_or_else(|| AppError::BadRequest("missing required PDF 'file' upload".to_string()))?;
    let fill_req: PdfFormFillRequest = match payload_json {
        Some(raw) if !raw.trim().is_empty() => serde_json::from_str(&raw).map_err(|err| {
            AppError::BadRequest(format!("invalid form fill JSON payload: {err}"))
        })?,
        _ => PdfFormFillRequest::default(),
    };

    let want_preview = response_mode == "preview";
    let (fill_result, preview_pages) = tokio::task::spawn_blocking(move || {
        let filled = fill_pdf_form(&pdf_bytes, &fill_req)?;
        let pages = if want_preview {
            render_pdf_preview_pages(&filled.pdf_bytes, preview_width)?
        } else {
            Vec::new()
        };
        Ok::<_, crate::pipeline::ConversionError>((filled, pages))
    })
    .await
    .map_err(|err| AppError::Internal(format!("fill task panicked: {err}")))?
    .map_err(AppError::from)?;

    let out_name = build_download_filename(
        filename.as_deref().or(Some("filled_form")),
        "pdf",
    );

    if want_preview {
        let envelope = FillPreviewResponse {
            filename: out_name,
            acro_fields_updated: fill_result.acro_fields_updated,
            overlays_stamped: fill_result.overlays_stamped,
            flattened: fill_result.flattened,
            warnings: fill_result.warnings,
            pages: preview_pages,
            pdf_base64: BASE64_STANDARD.encode(&fill_result.pdf_bytes),
        };
        return Ok((StatusCode::OK, Json(envelope)).into_response());
    }

    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/pdf"),
    );
    if let Ok(cd) = HeaderValue::from_str(&format!("attachment; filename=\"{out_name}\"")) {
        headers.insert(header::CONTENT_DISPOSITION, cd);
    }
    if let Ok(warn_json) = serde_json::to_string(&fill_result.warnings)
        && let Ok(hv) = HeaderValue::from_str(&warn_json)
    {
        headers.insert(HeaderName::from_static("x-conversion-warnings"), hv);
    }

    Ok((StatusCode::OK, headers, Body::from(fill_result.pdf_bytes)).into_response())
}

#[derive(Debug, Serialize)]
pub struct TemplatesListResponse {
    pub templates: Vec<FormTemplate>,
}

pub async fn list_templates_handler(
    State(state): State<Arc<AppState>>,
) -> Result<Json<TemplatesListResponse>, AppError> {
    let store = state.templates.clone();
    let templates = tokio::task::spawn_blocking(move || store.list())
        .await
        .map_err(|err| AppError::Internal(format!("template list task panicked: {err}")))??;
    Ok(Json(TemplatesListResponse { templates }))
}

pub async fn get_template_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let store = state.templates.clone();
    let tpl = tokio::task::spawn_blocking(move || store.get(&id))
        .await
        .map_err(|err| AppError::Internal(format!("template get task panicked: {err}")))??;
    match tpl {
        Some(found) => Ok((StatusCode::OK, Json(found)).into_response()),
        None => Err(AppError::BadRequest("template not found".to_string())),
    }
}

pub async fn save_template_handler(
    State(state): State<Arc<AppState>>,
    Json(template): Json<FormTemplate>,
) -> Result<Response, AppError> {
    let store = state.templates.clone();
    let saved = tokio::task::spawn_blocking(move || store.save(template))
        .await
        .map_err(|err| AppError::Internal(format!("template save task panicked: {err}")))??;
    Ok((StatusCode::OK, Json(saved)).into_response())
}

pub async fn delete_template_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let store = state.templates.clone();
    let deleted = tokio::task::spawn_blocking(move || store.delete(&id))
        .await
        .map_err(|err| AppError::Internal(format!("template delete task panicked: {err}")))??;
    Ok((
        StatusCode::OK,
        Json(serde_json::json!({ "deleted": deleted })),
    )
        .into_response())
}

