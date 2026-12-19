pub mod templates;
pub mod utf8_font;

use std::collections::{BTreeMap, HashMap};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Object, ObjectId, Stream, StringFormat, dictionary};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::pdf_forms::utf8_font::{EMBEDDED_FONT_RESOURCE_NAME, EmbeddedUtf8FontBuilder};
use crate::pdfium_runtime::{MAX_PDF_PAGES, render_page_to_png, with_pdfium};
use crate::pipeline::ConversionError;

/// Maximum number of preview PNG pages rendered in a single inspect/preview call.
pub const MAX_PREVIEW_PAGES: usize = 40;

/// Converts top-left normalized browser coordinates (`0.0..=1.0`) to PDF points (bottom-left origin).
pub fn normalized_ui_to_pdf_points(
    norm_x: f32,
    norm_y: f32,
    page_width_pt: f32,
    page_height_pt: f32,
) -> (f32, f32) {
    let pdf_x = norm_x.clamp(0.0, 1.0) * page_width_pt;
    let pdf_y = (1.0 - norm_y.clamp(0.0, 1.0)) * page_height_pt;
    (pdf_x, pdf_y)
}

/// Converts a PDF-point rectangle `[x0, y0, x1, y1]` (bottom-left origin) into
/// normalized top-left UI box coordinates `[norm_x, norm_y, norm_w, norm_h]`.
pub fn pdf_rect_to_normalized_ui(
    rect: [f32; 4],
    page_box: [f32; 4],
) -> [f32; 4] {
    let box_w = (page_box[2] - page_box[0]).max(1.0);
    let box_h = (page_box[3] - page_box[1]).max(1.0);
    let x0 = rect[0].min(rect[2]);
    let x1 = rect[0].max(rect[2]);
    let y0 = rect[1].min(rect[3]);
    let y1 = rect[1].max(rect[3]);

    let norm_x = ((x0 - page_box[0]) / box_w).clamp(0.0, 1.0);
    let norm_y = (1.0 - (y1 - page_box[1]) / box_h).clamp(0.0, 1.0);
    let norm_w = ((x1 - x0) / box_w).clamp(0.0, 1.0);
    let norm_h = ((y1 - y0) / box_h).clamp(0.0, 1.0);
    [norm_x, norm_y, norm_w, norm_h]
}

/// Page geometry and preview PNG returned by `POST /api/pdf-forms/inspect`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PdfFormPageInfo {
    pub page: u32,
    pub width_pt: f32,
    pub height_pt: f32,
    pub rotation: i32,
    pub preview_png_base64: String,
}

/// Interactive AcroForm field metadata discovered during PDF inspection.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcroFieldInfo {
    pub name: String,
    pub field_type: String,
    pub page: u32,
    pub rect_pt: [f32; 4],
    pub rect_norm: [f32; 4],
    pub value: String,
    pub options: Vec<String>,
    pub read_only: bool,
}

/// Inspection summary returned by `POST /api/pdf-forms/inspect`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PdfFormInspectResult {
    pub doc_hash: String,
    pub has_acroform: bool,
    pub page_count: usize,
    pub pages: Vec<PdfFormPageInfo>,
    pub fields: Vec<AcroFieldInfo>,
    pub warnings: Vec<String>,
}

/// Kind of overlay element stamped onto a flat PDF page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OverlayKind {
    #[default]
    Text,
    Check,
    Cross,
}

/// Exact field overlay specification for flat/scanned PDFs (or supplemental stamps).
/// Supports either normalized browser coordinates (`norm_x`, `norm_y` in `0.0..=1.0`, top-left origin)
/// or explicit PDF point coordinates (`x_pt`, `y_pt`, bottom-left origin).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OverlayField {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub label: String,
    pub page: u32,
    #[serde(default)]
    pub kind: OverlayKind,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub norm_x: Option<f32>,
    #[serde(default)]
    pub norm_y: Option<f32>,
    #[serde(default)]
    pub x_pt: Option<f32>,
    #[serde(default)]
    pub y_pt: Option<f32>,
    #[serde(default = "default_font_size")]
    pub font_size: f32,
    #[serde(default)]
    pub color_hex: Option<String>,
}

fn default_font_size() -> f32 {
    11.0
}

/// Request payload for `POST /api/pdf-forms/fill`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PdfFormFillRequest {
    #[serde(default)]
    pub acro_values: BTreeMap<String, String>,
    #[serde(default)]
    pub overlays: Vec<OverlayField>,
    #[serde(default)]
    pub flatten: bool,
}

/// Result of in-place PDF form completion.
#[derive(Debug, Clone)]
pub struct PdfFormFillResult {
    pub pdf_bytes: Vec<u8>,
    pub acro_fields_updated: usize,
    pub overlays_stamped: usize,
    pub flattened: bool,
    pub warnings: Vec<String>,
}

/// Computes a short deterministic SHA-256 fingerprint for template matching.
pub fn compute_doc_hash(pdf_bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(pdf_bytes);
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(16);
    for byte in digest.iter().take(8) {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// Inspects a PDF document: discovers AcroForm widgets via `lopdf` and renders exact
/// page preview PNGs via PDFium without mutating the document.
pub fn inspect_pdf_form(
    pdf_bytes: &[u8],
    preview_width_px: i32,
) -> Result<PdfFormInspectResult, ConversionError> {
    if !pdf_bytes.starts_with(b"%PDF-") {
        return Err(ConversionError::InvalidInput(
            "input is not a valid PDF document".to_string(),
        ));
    }

    let doc_hash = compute_doc_hash(pdf_bytes);
    let lopdf_doc = lopdf::Document::load_mem(pdf_bytes)
        .map_err(|err| ConversionError::InvalidInput(format!("failed loading PDF: {err}")))?;

    let pages_map = lopdf_doc.get_pages();
    let page_count = pages_map.len();
    if page_count == 0 {
        return Err(ConversionError::InvalidInput(
            "PDF contains zero pages".to_string(),
        ));
    }
    if page_count > MAX_PDF_PAGES {
        return Err(ConversionError::InvalidInput(format!(
            "PDF exceeds maximum page count of {MAX_PDF_PAGES}"
        )));
    }

    let mut page_boxes: HashMap<u32, [f32; 4]> = HashMap::new();
    let mut page_rotations: HashMap<u32, i32> = HashMap::new();
    let mut obj_to_page_num: HashMap<ObjectId, u32> = HashMap::new();
    let mut annot_to_page_num: HashMap<ObjectId, u32> = HashMap::new();

    for (&page_num, &page_id) in &pages_map {
        obj_to_page_num.insert(page_id, page_num);
        let box_rect = resolve_page_box(&lopdf_doc, page_id);
        page_boxes.insert(page_num, box_rect);
        page_rotations.insert(page_num, resolve_page_rotation(&lopdf_doc, page_id));

        if let Ok(page_dict) = lopdf_doc.get_dictionary(page_id)
            && let Ok(annots) = resolve_array(&lopdf_doc, page_dict, b"Annots")
        {
            for item in annots {
                if let Object::Reference(annot_id) = item {
                    annot_to_page_num.insert(annot_id, page_num);
                }
            }
        }
    }

    let (has_acroform, fields) =
        extract_acroform_fields(&lopdf_doc, &obj_to_page_num, &annot_to_page_num, &page_boxes);

    let mut warnings = Vec::new();
    let render_limit = page_count.min(MAX_PREVIEW_PAGES);
    if page_count > MAX_PREVIEW_PAGES {
        warnings.push(format!(
            "rendered previews for first {MAX_PREVIEW_PAGES} of {page_count} pages"
        ));
    }

    let pages = with_pdfium(|pdfium| {
        let pdf_doc = pdfium
            .load_pdf_from_byte_slice(pdf_bytes, None)
            .map_err(|err| ConversionError::InvalidInput(format!("PDFium load failed: {err}")))?;
        let mut out_pages = Vec::with_capacity(render_limit);
        for (idx, page) in pdf_doc.pages().iter().take(render_limit).enumerate() {
            let page_num = (idx + 1) as u32;
            let png_bytes = render_page_to_png(&page, preview_width_px)?;
            let rotation = page_rotations.get(&page_num).copied().unwrap_or(0);
            out_pages.push(PdfFormPageInfo {
                page: page_num,
                width_pt: page.width().value,
                height_pt: page.height().value,
                rotation,
                preview_png_base64: BASE64_STANDARD.encode(&png_bytes),
            });
        }
        Ok(out_pages)
    })?;

    Ok(PdfFormInspectResult {
        doc_hash,
        has_acroform,
        page_count,
        pages,
        fields,
        warnings,
    })
}

/// Renders PNG previews for pages of a filled PDF (used for visual confirmation before download).
pub fn render_pdf_preview_pages(
    pdf_bytes: &[u8],
    preview_width_px: i32,
) -> Result<Vec<PdfFormPageInfo>, ConversionError> {
    with_pdfium(|pdfium| {
        let pdf_doc = pdfium
            .load_pdf_from_byte_slice(pdf_bytes, None)
            .map_err(|err| ConversionError::InvalidInput(format!("PDFium load failed: {err}")))?;
        let mut out_pages = Vec::new();
        for (idx, page) in pdf_doc.pages().iter().take(MAX_PREVIEW_PAGES).enumerate() {
            let page_num = (idx + 1) as u32;
            let png_bytes = render_page_to_png(&page, preview_width_px)?;
            out_pages.push(PdfFormPageInfo {
                page: page_num,
                width_pt: page.width().value,
                height_pt: page.height().value,
                rotation: 0,
                preview_png_base64: BASE64_STANDARD.encode(&png_bytes),
            });
        }
        Ok(out_pages)
    })
}

/// Completes a PDF form **in place** with zero layout shift:
/// - AcroForm fields: writes `/V` + UTF-8 appearance streams directly on the original PDF,
///   optionally flattening widgets into static page overlays.
/// - Flat / overlay fields: leaves every original page stream 100% intact and appends an
///   isolated overlay stream stamping UTF-8 text or checkmarks at exact PDF-point coordinates.
pub fn fill_pdf_form(
    pdf_bytes: &[u8],
    req: &PdfFormFillRequest,
) -> Result<PdfFormFillResult, ConversionError> {
    if !pdf_bytes.starts_with(b"%PDF-") {
        return Err(ConversionError::InvalidInput(
            "input is not a valid PDF document".to_string(),
        ));
    }

    let mut doc = lopdf::Document::load_mem(pdf_bytes)
        .map_err(|err| ConversionError::InvalidInput(format!("failed loading PDF: {err}")))?;

    let pages_map = doc.get_pages();
    if pages_map.is_empty() {
        return Err(ConversionError::InvalidInput(
            "PDF contains zero pages".to_string(),
        ));
    }
    if pages_map.len() > MAX_PDF_PAGES {
        return Err(ConversionError::InvalidInput(format!(
            "PDF exceeds maximum page count of {MAX_PDF_PAGES}"
        )));
    }

    let mut obj_to_page_num: HashMap<ObjectId, u32> = HashMap::new();
    let mut annot_to_page_num: HashMap<ObjectId, u32> = HashMap::new();
    let mut page_boxes: HashMap<u32, [f32; 4]> = HashMap::new();
    let mut page_rotations: HashMap<u32, i32> = HashMap::new();

    for (&page_num, &page_id) in &pages_map {
        obj_to_page_num.insert(page_id, page_num);
        page_boxes.insert(page_num, resolve_page_box(&doc, page_id));
        page_rotations.insert(page_num, resolve_page_rotation(&doc, page_id));
        if let Ok(page_dict) = doc.get_dictionary(page_id)
            && let Ok(annots) = resolve_array(&doc, page_dict, b"Annots")
        {
            for item in annots {
                if let Object::Reference(annot_id) = item {
                    annot_to_page_num.insert(annot_id, page_num);
                }
            }
        }
    }

    let mut warnings = Vec::new();
    let mut font_builder = EmbeddedUtf8FontBuilder::new()?;
    let mut needs_embedded_font = false;

    // 1. Collect AcroForm widget bindings so we can update `/V`, build UTF-8 appearances, or flatten.
    let acro_widgets = collect_acro_widgets(&doc, &obj_to_page_num, &annot_to_page_num);
    let mut acro_fields_updated = 0usize;
    let mut updated_widget_values: Vec<(AcroWidgetBinding, String)> = Vec::new();

    for widget in &acro_widgets {
        if let Some(new_value) = req.acro_values.get(&widget.name) {
            acro_fields_updated += 1;
            needs_embedded_font = true;
            // Pre-register every glyph needed so `/W` and `/ToUnicode` cover this field.
            let _ = font_builder.encode_text_to_gid_bytes(new_value);
            updated_widget_values.push((widget.clone(), new_value.clone()));
        } else if req.flatten && !widget.current_value.is_empty() {
            needs_embedded_font = true;
            let _ = font_builder.encode_text_to_gid_bytes(&widget.current_value);
            updated_widget_values.push((widget.clone(), widget.current_value.clone()));
        }
    }

    // Warn if caller provided AcroForm field names that did not exist in the PDF.
    for key in req.acro_values.keys() {
        if !acro_widgets.iter().any(|w| &w.name == key) {
            warnings.push(format!("AcroForm field '{key}' not found in PDF"));
        }
    }

    // Pre-register glyphs for every overlay field.
    let mut overlays_by_page: BTreeMap<u32, Vec<OverlayField>> = BTreeMap::new();
    let mut overlays_stamped = 0usize;
    for overlay in &req.overlays {
        if !pages_map.contains_key(&overlay.page) {
            warnings.push(format!(
                "overlay on page {} ignored (PDF has {} pages)",
                overlay.page,
                pages_map.len()
            ));
            continue;
        }
        if overlay.kind == OverlayKind::Text && overlay.text.is_empty() {
            continue;
        }
        if overlay.kind == OverlayKind::Text {
            needs_embedded_font = true;
            let _ = font_builder.encode_text_to_gid_bytes(&overlay.text);
        }
        overlays_by_page
            .entry(overlay.page)
            .or_default()
            .push(overlay.clone());
        overlays_stamped += 1;
    }

    // Embed our UTF-8 TrueType font once if any text field or overlay needs it.
    let embedded_font_id = if needs_embedded_font {
        Some(font_builder.embed_into_document(&mut doc)?)
    } else {
        None
    };

    // 2. Apply AcroForm updates in place (or flatten them directly into static page overlays).
    let mut flattened_ops_by_page: BTreeMap<u32, Vec<Operation>> = BTreeMap::new();
    for (widget, value) in &updated_widget_values {
        if req.flatten {
            let ops = build_widget_flatten_ops(widget, value, &mut font_builder);
            flattened_ops_by_page
                .entry(widget.page)
                .or_default()
                .extend(ops);
        } else {
            apply_acro_widget_update(&mut doc, widget, value, &mut font_builder, embedded_font_id)?;
        }
    }

    if req.flatten && !acro_widgets.is_empty() {
        remove_acroform_widgets(&mut doc, &pages_map, &acro_widgets)?;
    } else if acro_fields_updated > 0 {
        set_acroform_need_appearances(&mut doc, embedded_font_id);
    }

    // 3. Append isolated overlay streams (keeping every original page stream 100% untouched).
    let mut pages_to_stamp: BTreeMap<u32, Vec<Operation>> = BTreeMap::new();
    for (page_num, ops) in flattened_ops_by_page {
        pages_to_stamp.entry(page_num).or_default().extend(ops);
    }

    for (page_num, fields) in overlays_by_page {
        let box_rect = page_boxes.get(&page_num).copied().unwrap_or([0.0, 0.0, 595.0, 842.0]);
        let rotation = page_rotations.get(&page_num).copied().unwrap_or(0);
        let entry = pages_to_stamp.entry(page_num).or_default();

        for field in fields {
            let (x_pt, y_pt) = resolve_overlay_coords(&field, box_rect, rotation);
            let font_size = field.font_size.clamp(5.0, 72.0);
            let (r, g, b) = parse_hex_color(field.color_hex.as_deref().unwrap_or("#111827"));

            match field.kind {
                OverlayKind::Text => {
                    let gids = font_builder.encode_text_to_gid_bytes(&field.text);
                    let tm = rotated_text_matrix(x_pt, y_pt, rotation);
                    entry.push(Operation::new("q", vec![]));
                    entry.push(Operation::new(
                        "rg",
                        vec![pdf_real(r), pdf_real(g), pdf_real(b)],
                    ));
                    entry.push(Operation::new("BT", vec![]));
                    entry.push(Operation::new(
                        "Tf",
                        vec![
                            Object::Name(EMBEDDED_FONT_RESOURCE_NAME.as_bytes().to_vec()),
                            pdf_real(font_size),
                        ],
                    ));
                    entry.push(Operation::new("Tm", tm));
                    entry.push(Operation::new(
                        "Tj",
                        vec![Object::String(gids, StringFormat::Hexadecimal)],
                    ));
                    entry.push(Operation::new("ET", vec![]));
                    entry.push(Operation::new("Q", vec![]));
                }
                OverlayKind::Check => {
                    append_vector_checkmark(entry, x_pt, y_pt, font_size, (r, g, b));
                }
                OverlayKind::Cross => {
                    append_vector_cross(entry, x_pt, y_pt, font_size, (r, g, b));
                }
            }
        }
    }

    for (page_num, ops) in pages_to_stamp {
        if ops.is_empty() {
            continue;
        }
        let Some(&page_id) = pages_map.get(&page_num) else {
            continue;
        };
        if let Some(font_id) = embedded_font_id {
            attach_font_to_page(&mut doc, page_id, font_id)?;
        }
        let overlay_bytes = Content { operations: ops }
            .encode()
            .map_err(|err| ConversionError::Engine(format!("failed encoding overlay stream: {err}")))?;
        append_isolated_page_overlay(&mut doc, page_id, overlay_bytes)?;
    }

    let mut out_bytes = Vec::new();
    doc.save_to(&mut out_bytes)
        .map_err(|err| ConversionError::Engine(format!("failed serializing filled PDF: {err}")))?;

    Ok(PdfFormFillResult {
        pdf_bytes: out_bytes,
        acro_fields_updated,
        overlays_stamped,
        flattened: req.flatten,
        warnings,
    })
}

fn pdf_real(v: f32) -> Object {
    Object::Real(f64::from(v))
}

/// Resolves an overlay field's `(x, y)` coordinates in unrotated PDF user space.
fn resolve_overlay_coords(field: &OverlayField, box_rect: [f32; 4], rotation: i32) -> (f32, f32) {
    if let (Some(x_pt), Some(y_pt)) = (field.x_pt, field.y_pt) {
        return (x_pt, y_pt);
    }

    let norm_x = field.norm_x.unwrap_or(0.1).clamp(0.0, 1.0);
    let norm_y = field.norm_y.unwrap_or(0.1).clamp(0.0, 1.0);
    let box_w = box_rect[2] - box_rect[0];
    let box_h = box_rect[3] - box_rect[1];

    match rotation.rem_euclid(360) {
        90 => {
            let x = box_rect[0] + norm_y * box_w;
            let y = box_rect[1] + norm_x * box_h;
            (x, y)
        }
        180 => {
            let x = box_rect[0] + (1.0 - norm_x) * box_w;
            let y = box_rect[1] + norm_y * box_h;
            (x, y)
        }
        270 => {
            let x = box_rect[0] + (1.0 - norm_y) * box_w;
            let y = box_rect[1] + (1.0 - norm_x) * box_h;
            (x, y)
        }
        _ => {
            let (rel_x, rel_y) = normalized_ui_to_pdf_points(norm_x, norm_y, box_w, box_h);
            (box_rect[0] + rel_x, box_rect[1] + rel_y)
        }
    }
}

fn rotated_text_matrix(x: f32, y: f32, rotation: i32) -> Vec<Object> {
    let (a, b, c, d) = match rotation.rem_euclid(360) {
        90 => (0.0, -1.0, 1.0, 0.0),
        180 => (-1.0, 0.0, 0.0, -1.0),
        270 => (0.0, 1.0, -1.0, 0.0),
        _ => (1.0, 0.0, 0.0, 1.0),
    };
    vec![
        Object::Real(a),
        Object::Real(b),
        Object::Real(c),
        Object::Real(d),
        pdf_real(x),
        pdf_real(y),
    ]
}

fn append_vector_checkmark(ops: &mut Vec<Operation>, x: f32, y: f32, size: f32, rgb: (f32, f32, f32)) {
    let stroke_w = (size * 0.14).clamp(1.0, 3.0);
    ops.push(Operation::new("q", vec![]));
    ops.push(Operation::new(
        "RG",
        vec![pdf_real(rgb.0), pdf_real(rgb.1), pdf_real(rgb.2)],
    ));
    ops.push(Operation::new("w", vec![pdf_real(stroke_w)]));
    ops.push(Operation::new("J", vec![Object::Integer(1)]));
    ops.push(Operation::new("j", vec![Object::Integer(1)]));
    ops.push(Operation::new(
        "m",
        vec![pdf_real(x), pdf_real(y + size * 0.42)],
    ));
    ops.push(Operation::new(
        "l",
        vec![pdf_real(x + size * 0.34), pdf_real(y + size * 0.08)],
    ));
    ops.push(Operation::new(
        "l",
        vec![pdf_real(x + size * 0.92), pdf_real(y + size * 0.86)],
    ));
    ops.push(Operation::new("S", vec![]));
    ops.push(Operation::new("Q", vec![]));
}

fn append_vector_cross(ops: &mut Vec<Operation>, x: f32, y: f32, size: f32, rgb: (f32, f32, f32)) {
    let stroke_w = (size * 0.14).clamp(1.0, 3.0);
    let s = size * 0.78;
    ops.push(Operation::new("q", vec![]));
    ops.push(Operation::new(
        "RG",
        vec![pdf_real(rgb.0), pdf_real(rgb.1), pdf_real(rgb.2)],
    ));
    ops.push(Operation::new("w", vec![pdf_real(stroke_w)]));
    ops.push(Operation::new("J", vec![Object::Integer(1)]));
    ops.push(Operation::new("m", vec![pdf_real(x), pdf_real(y)]));
    ops.push(Operation::new("l", vec![pdf_real(x + s), pdf_real(y + s)]));
    ops.push(Operation::new("m", vec![pdf_real(x), pdf_real(y + s)]));
    ops.push(Operation::new("l", vec![pdf_real(x + s), pdf_real(y)]));
    ops.push(Operation::new("S", vec![]));
    ops.push(Operation::new("Q", vec![]));
}

fn parse_hex_color(hex: &str) -> (f32, f32, f32) {
    let clean = hex.trim().trim_start_matches('#');
    if clean.len() == 6
        && let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&clean[0..2], 16),
            u8::from_str_radix(&clean[2..4], 16),
            u8::from_str_radix(&clean[4..6], 16),
        )
    {
        return (
            f32::from(r) / 255.0,
            f32::from(g) / 255.0,
            f32::from(b) / 255.0,
        );
    }
    (0.07, 0.09, 0.15)
}

/// Appends an overlay content stream to `page_id` while wrapping existing content stream references
/// inside `q` / `Q` so original streams remain 100% unmodified and graphics state resets cleanly.
fn append_isolated_page_overlay(
    doc: &mut lopdf::Document,
    page_id: ObjectId,
    overlay_bytes: Vec<u8>,
) -> Result<(), ConversionError> {
    let q_id = doc.add_object(Stream::new(Dictionary::new(), b"q\n".to_vec()));
    let big_q_id = doc.add_object(Stream::new(Dictionary::new(), b"\nQ\n".to_vec()));
    let overlay_id = doc.add_object(Stream::new(Dictionary::new(), overlay_bytes));

    let existing_refs: Vec<Object> = {
        let page_dict = doc.get_dictionary(page_id).map_err(|err| {
            ConversionError::Engine(format!("failed reading page dictionary: {err}"))
        })?;
        match page_dict.get(b"Contents") {
            Ok(Object::Reference(r)) => vec![Object::Reference(*r)],
            Ok(Object::Array(arr)) => arr.clone(),
            _ => Vec::new(),
        }
    };

    let mut new_contents = Vec::with_capacity(existing_refs.len() + 3);
    if !existing_refs.is_empty() {
        new_contents.push(Object::Reference(q_id));
        new_contents.extend(existing_refs);
        new_contents.push(Object::Reference(big_q_id));
    }
    new_contents.push(Object::Reference(overlay_id));

    let page_dict = doc.get_dictionary_mut(page_id).map_err(|err| {
        ConversionError::Engine(format!("failed mutating page dictionary: {err}"))
    })?;
    page_dict.set("Contents", Object::Array(new_contents));
    Ok(())
}

/// Attaches our embedded Type0 UTF-8 font to the page's `/Resources /Font` dictionary safely
/// (cloning inherited or indirect resource dicts so sibling pages are not unexpectedly mutated).
fn attach_font_to_page(
    doc: &mut lopdf::Document,
    page_id: ObjectId,
    font_id: ObjectId,
) -> Result<(), ConversionError> {
    let mut resources = match doc.get_dictionary(page_id).and_then(|d| d.get(b"Resources")) {
        Ok(Object::Dictionary(d)) => d.clone(),
        Ok(Object::Reference(ref_id)) => doc
            .get_dictionary(*ref_id)
            .cloned()
            .unwrap_or_default(),
        _ => Dictionary::new(),
    };

    let mut fonts = match resources.get(b"Font") {
        Ok(Object::Dictionary(d)) => d.clone(),
        Ok(Object::Reference(ref_id)) => doc
            .get_dictionary(*ref_id)
            .cloned()
            .unwrap_or_default(),
        _ => Dictionary::new(),
    };

    fonts.set(EMBEDDED_FONT_RESOURCE_NAME, Object::Reference(font_id));
    resources.set("Font", Object::Dictionary(fonts));

    let page_dict = doc.get_dictionary_mut(page_id).map_err(|err| {
        ConversionError::Engine(format!("failed updating page resources: {err}"))
    })?;
    page_dict.set("Resources", Object::Dictionary(resources));
    Ok(())
}

#[derive(Debug, Clone)]
struct AcroWidgetBinding {
    widget_id: ObjectId,
    parent_id: Option<ObjectId>,
    name: String,
    field_type: String,
    page: u32,
    rect: [f32; 4],
    current_value: String,
    on_state: String,
}

fn extract_acroform_fields(
    doc: &lopdf::Document,
    obj_to_page_num: &HashMap<ObjectId, u32>,
    annot_to_page_num: &HashMap<ObjectId, u32>,
    page_boxes: &HashMap<u32, [f32; 4]>,
) -> (bool, Vec<AcroFieldInfo>) {
    let Ok(catalog) = doc.catalog() else {
        return (false, Vec::new());
    };
    let Ok(acro_dict) = resolve_dict(doc, catalog, b"AcroForm") else {
        return (false, Vec::new());
    };
    let Ok(root_fields) = resolve_array(doc, &acro_dict, b"Fields") else {
        return (true, Vec::new());
    };

    let mut out = Vec::new();
    for item in root_fields {
        if let Object::Reference(field_id) = item {
            walk_acro_field_info(
                doc,
                field_id,
                "",
                None,
                0,
                None,
                &[],
                obj_to_page_num,
                annot_to_page_num,
                page_boxes,
                &mut out,
            );
        }
    }

    (true, out)
}

#[allow(clippy::too_many_arguments)]
fn walk_acro_field_info(
    doc: &lopdf::Document,
    field_id: ObjectId,
    prefix: &str,
    inherited_ft: Option<&str>,
    inherited_ff: i64,
    inherited_val: Option<&str>,
    inherited_opts: &[String],
    obj_to_page_num: &HashMap<ObjectId, u32>,
    annot_to_page_num: &HashMap<ObjectId, u32>,
    page_boxes: &HashMap<u32, [f32; 4]>,
    out: &mut Vec<AcroFieldInfo>,
) {
    let Ok(dict) = doc.get_dictionary(field_id) else {
        return;
    };

    let local_name = dict.get(b"T").ok().and_then(decode_pdf_string);
    let full_name = match (&local_name, prefix.is_empty()) {
        (Some(n), true) => n.clone(),
        (Some(n), false) => format!("{prefix}.{n}"),
        (None, _) => prefix.to_string(),
    };

    let ft = dict
        .get(b"FT")
        .ok()
        .and_then(|o| o.as_name().ok())
        .and_then(|b| std::str::from_utf8(b).ok())
        .or(inherited_ft);
    let ff = dict
        .get(b"Ff")
        .ok()
        .and_then(|o| o.as_i64().ok())
        .unwrap_or(inherited_ff);

    let local_val = dict.get(b"V").ok().and_then(decode_pdf_value_or_name);
    let effective_val = local_val.as_deref().or(inherited_val).unwrap_or("");

    let local_opts = extract_choice_options(doc, dict);
    let effective_opts: &[String] = if local_opts.is_empty() {
        inherited_opts
    } else {
        &local_opts
    };

    if let Ok(kids) = resolve_array(doc, dict, b"Kids")
        && !kids.is_empty()
    {
        for kid in kids {
            if let Object::Reference(kid_id) = kid {
                walk_acro_field_info(
                    doc,
                    kid_id,
                    &full_name,
                    ft,
                    ff,
                    Some(effective_val),
                    effective_opts,
                    obj_to_page_num,
                    annot_to_page_num,
                    page_boxes,
                    out,
                );
            }
        }
        return;
    }

    if full_name.is_empty() {
        return;
    }

    let rect = extract_rect(dict).unwrap_or([0.0, 0.0, 0.0, 0.0]);
    let page = resolve_widget_page(dict, field_id, obj_to_page_num, annot_to_page_num);
    let page_box = page_boxes
        .get(&page)
        .copied()
        .unwrap_or([0.0, 0.0, 595.0, 842.0]);
    let rect_norm = pdf_rect_to_normalized_ui(rect, page_box);

    let field_type = classify_field_type(ft, ff);
    let mut options = effective_opts.to_vec();
    if field_type == "checkbox" || field_type == "radio" {
        let on_state = discover_button_on_state(doc, dict);
        if options.is_empty() {
            options.push(on_state);
        }
    }

    let normalized_value = if field_type == "checkbox" {
        if effective_val.is_empty() || effective_val.eq_ignore_ascii_case("off") {
            "false".to_string()
        } else {
            "true".to_string()
        }
    } else {
        effective_val.to_string()
    };

    out.push(AcroFieldInfo {
        name: full_name,
        field_type: field_type.to_string(),
        page,
        rect_pt: rect,
        rect_norm,
        value: normalized_value,
        options,
        read_only: (ff & 1) != 0,
    });
}

fn collect_acro_widgets(
    doc: &lopdf::Document,
    obj_to_page_num: &HashMap<ObjectId, u32>,
    annot_to_page_num: &HashMap<ObjectId, u32>,
) -> Vec<AcroWidgetBinding> {
    let Ok(catalog) = doc.catalog() else {
        return Vec::new();
    };
    let Ok(acro_dict) = resolve_dict(doc, catalog, b"AcroForm") else {
        return Vec::new();
    };
    let Ok(root_fields) = resolve_array(doc, &acro_dict, b"Fields") else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for item in root_fields {
        if let Object::Reference(field_id) = item {
            walk_acro_widgets(
                doc,
                field_id,
                None,
                "",
                None,
                0,
                None,
                obj_to_page_num,
                annot_to_page_num,
                &mut out,
            );
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn walk_acro_widgets(
    doc: &lopdf::Document,
    field_id: ObjectId,
    parent_id: Option<ObjectId>,
    prefix: &str,
    inherited_ft: Option<&str>,
    inherited_ff: i64,
    inherited_val: Option<&str>,
    obj_to_page_num: &HashMap<ObjectId, u32>,
    annot_to_page_num: &HashMap<ObjectId, u32>,
    out: &mut Vec<AcroWidgetBinding>,
) {
    let Ok(dict) = doc.get_dictionary(field_id) else {
        return;
    };
    let local_name = dict.get(b"T").ok().and_then(decode_pdf_string);
    let full_name = match (&local_name, prefix.is_empty()) {
        (Some(n), true) => n.clone(),
        (Some(n), false) => format!("{prefix}.{n}"),
        (None, _) => prefix.to_string(),
    };
    let ft = dict
        .get(b"FT")
        .ok()
        .and_then(|o| o.as_name().ok())
        .and_then(|b| std::str::from_utf8(b).ok())
        .or(inherited_ft);
    let ff = dict
        .get(b"Ff")
        .ok()
        .and_then(|o| o.as_i64().ok())
        .unwrap_or(inherited_ff);
    let local_val = dict.get(b"V").ok().and_then(decode_pdf_value_or_name);
    let effective_val = local_val.as_deref().or(inherited_val).unwrap_or("");

    if let Ok(kids) = resolve_array(doc, dict, b"Kids")
        && !kids.is_empty()
    {
        for kid in kids {
            if let Object::Reference(kid_id) = kid {
                walk_acro_widgets(
                    doc,
                    kid_id,
                    Some(field_id),
                    &full_name,
                    ft,
                    ff,
                    Some(effective_val),
                    obj_to_page_num,
                    annot_to_page_num,
                    out,
                );
            }
        }
        return;
    }

    if full_name.is_empty() {
        return;
    }

    let rect = extract_rect(dict).unwrap_or([0.0, 0.0, 0.0, 0.0]);
    let page = resolve_widget_page(dict, field_id, obj_to_page_num, annot_to_page_num);
    let field_type = classify_field_type(ft, ff).to_string();
    let on_state = discover_button_on_state(doc, dict);

    out.push(AcroWidgetBinding {
        widget_id: field_id,
        parent_id,
        name: full_name,
        field_type,
        page,
        rect,
        current_value: effective_val.to_string(),
        on_state,
    });
}

fn apply_acro_widget_update(
    doc: &mut lopdf::Document,
    widget: &AcroWidgetBinding,
    value: &str,
    font_builder: &mut EmbeddedUtf8FontBuilder,
    embedded_font_id: Option<ObjectId>,
) -> Result<(), ConversionError> {
    if widget.field_type == "checkbox" || widget.field_type == "radio" {
        let checked = matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "true" | "1" | "yes" | "on" | "x" | "si" | "sí"
        ) || value.trim() == widget.on_state;

        let state_name = if checked {
            widget.on_state.as_str()
        } else {
            "Off"
        };

        if let Some(parent_id) = widget.parent_id
            && let Ok(parent_dict) = doc.get_dictionary_mut(parent_id)
        {
            parent_dict.set("V", Object::Name(state_name.as_bytes().to_vec()));
        }
        if let Ok(widget_dict) = doc.get_dictionary_mut(widget.widget_id) {
            widget_dict.set("V", Object::Name(state_name.as_bytes().to_vec()));
            widget_dict.set("AS", Object::Name(state_name.as_bytes().to_vec()));
        }
        return Ok(());
    }

    let encoded_val = encode_pdf_text_value(value);
    if let Some(parent_id) = widget.parent_id
        && let Ok(parent_dict) = doc.get_dictionary_mut(parent_id)
    {
        parent_dict.set("V", encoded_val.clone());
    }

    // Build an explicit normal appearance XObject (`/AP /N`) using our embedded UTF-8 font
    // so Spanish diacritics render identically across all viewers and PDFium.
    let ap_stream_id = if let Some(font_id) = embedded_font_id {
        let width = (widget.rect[2] - widget.rect[0]).abs().max(20.0);
        let height = (widget.rect[3] - widget.rect[1]).abs().max(12.0);
        let font_size = (height * 0.62).clamp(7.0, 12.0);
        let baseline_y = ((height - font_size) * 0.5).max(2.0);
        let gids = font_builder.encode_text_to_gid_bytes(value);

        let ops = vec![
            Operation::new("BMC", vec![Object::Name(b"Tx".to_vec())]),
            Operation::new("q", vec![]),
            Operation::new(
                "rg",
                vec![Object::Real(0.05), Object::Real(0.08), Object::Real(0.14)],
            ),
            Operation::new("BT", vec![]),
            Operation::new(
                "Tf",
                vec![
                    Object::Name(EMBEDDED_FONT_RESOURCE_NAME.as_bytes().to_vec()),
                    pdf_real(font_size),
                ],
            ),
            Operation::new("Td", vec![Object::Real(2.5), pdf_real(baseline_y)]),
            Operation::new(
                "Tj",
                vec![Object::String(gids, StringFormat::Hexadecimal)],
            ),
            Operation::new("ET", vec![]),
            Operation::new("Q", vec![]),
            Operation::new("EMC", vec![]),
        ];

        let stream_bytes = Content { operations: ops }
            .encode()
            .map_err(|err| ConversionError::Engine(format!("appearance stream encode error: {err}")))?;

        let mut font_res = Dictionary::new();
        font_res.set(EMBEDDED_FONT_RESOURCE_NAME, Object::Reference(font_id));
        let mut resources = Dictionary::new();
        resources.set("Font", Object::Dictionary(font_res));

        let xobj = Stream::new(
            dictionary! {
                "Type" => "XObject",
                "Subtype" => "Form",
                "FormType" => 1_i64,
                "BBox" => vec![
                    Object::Real(0.0),
                    Object::Real(0.0),
                    pdf_real(width),
                    pdf_real(height),
                ],
                "Resources" => Object::Dictionary(resources),
            },
            stream_bytes,
        );
        Some(doc.add_object(xobj))
    } else {
        None
    };

    if let Ok(widget_dict) = doc.get_dictionary_mut(widget.widget_id) {
        widget_dict.set("V", encoded_val);
        if let Some(ap_id) = ap_stream_id {
            widget_dict.set("AP", dictionary! { "N" => Object::Reference(ap_id) });
        }
    }

    Ok(())
}

fn build_widget_flatten_ops(
    widget: &AcroWidgetBinding,
    value: &str,
    font_builder: &mut EmbeddedUtf8FontBuilder,
) -> Vec<Operation> {
    let mut ops = Vec::new();
    let x0 = widget.rect[0].min(widget.rect[2]);
    let y0 = widget.rect[1].min(widget.rect[3]);
    let width = (widget.rect[2] - widget.rect[0]).abs();
    let height = (widget.rect[3] - widget.rect[1]).abs();

    if widget.field_type == "checkbox" || widget.field_type == "radio" {
        let checked = matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "true" | "1" | "yes" | "on" | "x" | "si" | "sí"
        ) || value.trim() == widget.on_state;
        if checked {
            let size = width.min(height).clamp(8.0, 24.0);
            append_vector_checkmark(
                &mut ops,
                x0 + (width - size) * 0.5,
                y0 + (height - size) * 0.5,
                size,
                (0.05, 0.08, 0.14),
            );
        }
        return ops;
    }

    if value.is_empty() {
        return ops;
    }
    let font_size = (height * 0.62).clamp(7.0, 12.0);
    let baseline_y = y0 + ((height - font_size) * 0.5).max(2.0);
    let gids = font_builder.encode_text_to_gid_bytes(value);

    ops.push(Operation::new("q", vec![]));
    ops.push(Operation::new(
        "rg",
        vec![Object::Real(0.05), Object::Real(0.08), Object::Real(0.14)],
    ));
    ops.push(Operation::new("BT", vec![]));
    ops.push(Operation::new(
        "Tf",
        vec![
            Object::Name(EMBEDDED_FONT_RESOURCE_NAME.as_bytes().to_vec()),
            pdf_real(font_size),
        ],
    ));
    ops.push(Operation::new(
        "Tm",
        vec![
            Object::Real(1.0),
            Object::Real(0.0),
            Object::Real(0.0),
            Object::Real(1.0),
            pdf_real(x0 + 2.5),
            pdf_real(baseline_y),
        ],
    ));
    ops.push(Operation::new(
        "Tj",
        vec![Object::String(gids, StringFormat::Hexadecimal)],
    ));
    ops.push(Operation::new("ET", vec![]));
    ops.push(Operation::new("Q", vec![]));
    ops
}

fn remove_acroform_widgets(
    doc: &mut lopdf::Document,
    pages_map: &BTreeMap<u32, ObjectId>,
    widgets: &[AcroWidgetBinding],
) -> Result<(), ConversionError> {
    let widget_ids: std::collections::HashSet<ObjectId> =
        widgets.iter().map(|w| w.widget_id).collect();

    for &page_id in pages_map.values() {
        let updated_annots = {
            let Ok(page_dict) = doc.get_dictionary(page_id) else {
                continue;
            };
            let Ok(annots) = resolve_array(doc, page_dict, b"Annots") else {
                continue;
            };
            annots
                .into_iter()
                .filter(|obj| match obj {
                    Object::Reference(id) => !widget_ids.contains(id),
                    _ => true,
                })
                .collect::<Vec<_>>()
        };

        if let Ok(page_dict) = doc.get_dictionary_mut(page_id) {
            if updated_annots.is_empty() {
                page_dict.remove(b"Annots");
            } else {
                page_dict.set("Annots", Object::Array(updated_annots));
            }
        }
    }

    if let Ok(catalog) = doc.catalog_mut() {
        catalog.remove(b"AcroForm");
    }
    Ok(())
}

fn set_acroform_need_appearances(doc: &mut lopdf::Document, embedded_font_id: Option<ObjectId>) {
    let acro_ref = doc
        .catalog()
        .ok()
        .and_then(|c| c.get(b"AcroForm").ok())
        .and_then(|o| o.as_reference().ok());

    let update_dict = |dict: &mut Dictionary| {
        dict.set("NeedAppearances", Object::Boolean(true));
        if let Some(font_id) = embedded_font_id {
            let mut dr = match dict.get(b"DR") {
                Ok(Object::Dictionary(d)) => d.clone(),
                _ => Dictionary::new(),
            };
            let mut fonts = match dr.get(b"Font") {
                Ok(Object::Dictionary(d)) => d.clone(),
                _ => Dictionary::new(),
            };
            fonts.set(EMBEDDED_FONT_RESOURCE_NAME, Object::Reference(font_id));
            dr.set("Font", Object::Dictionary(fonts));
            dict.set("DR", Object::Dictionary(dr));
        }
    };

    if let Some(ref_id) = acro_ref {
        if let Ok(dict) = doc.get_dictionary_mut(ref_id) {
            update_dict(dict);
        }
    } else if let Ok(catalog) = doc.catalog_mut()
        && let Ok(Object::Dictionary(dict)) = catalog.get_mut(b"AcroForm")
    {
        update_dict(dict);
    }
}

fn classify_field_type(ft: Option<&str>, ff: i64) -> &'static str {
    match ft {
        Some("Tx") => "text",
        Some("Btn") => {
            if (ff & (1 << 15)) != 0 {
                "radio"
            } else if (ff & (1 << 16)) != 0 {
                "button"
            } else {
                "checkbox"
            }
        }
        Some("Ch") => "dropdown",
        Some("Sig") => "signature",
        _ => "other",
    }
}

fn discover_button_on_state(doc: &lopdf::Document, dict: &Dictionary) -> String {
    if let Ok(ap) = resolve_dict(doc, dict, b"AP")
        && let Ok(n_dict) = resolve_dict(doc, &ap, b"N")
    {
        for (k, _) in n_dict.iter() {
            let name = String::from_utf8_lossy(k);
            if !name.eq_ignore_ascii_case("Off") {
                return name.into_owned();
            }
        }
    }
    "Yes".to_string()
}

fn extract_choice_options(doc: &lopdf::Document, dict: &Dictionary) -> Vec<String> {
    let Ok(arr) = resolve_array(doc, dict, b"Opt") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in arr {
        match item {
            Object::String(_, _) => {
                if let Some(s) = decode_pdf_string(&item) {
                    out.push(s);
                }
            }
            Object::Array(pair) => {
                if let Some(first) = pair.last().or_else(|| pair.first())
                    && let Some(s) = decode_pdf_string(first)
                {
                    out.push(s);
                }
            }
            _ => {}
        }
    }
    out
}

fn resolve_widget_page(
    dict: &Dictionary,
    widget_id: ObjectId,
    obj_to_page_num: &HashMap<ObjectId, u32>,
    annot_to_page_num: &HashMap<ObjectId, u32>,
) -> u32 {
    if let Some(&page) = annot_to_page_num.get(&widget_id) {
        return page;
    }
    if let Ok(Object::Reference(p_id)) = dict.get(b"P")
        && let Some(&page) = obj_to_page_num.get(p_id)
    {
        return page;
    }
    1
}

fn resolve_page_box(doc: &lopdf::Document, page_id: ObjectId) -> [f32; 4] {
    let mut cur = Some(page_id);
    while let Some(id) = cur {
        let Ok(dict) = doc.get_dictionary(id) else {
            break;
        };
        if let Some(crop) = extract_named_rect(doc, dict, b"CropBox") {
            return crop;
        }
        if let Some(media) = extract_named_rect(doc, dict, b"MediaBox") {
            return media;
        }
        cur = dict
            .get(b"Parent")
            .ok()
            .and_then(|o| o.as_reference().ok());
    }
    [0.0, 0.0, 595.0, 842.0]
}

fn resolve_page_rotation(doc: &lopdf::Document, page_id: ObjectId) -> i32 {
    let mut cur = Some(page_id);
    while let Some(id) = cur {
        let Ok(dict) = doc.get_dictionary(id) else {
            break;
        };
        if let Ok(rot) = dict.get(b"Rotate").and_then(|o| o.as_i64()) {
            return (rot as i32).rem_euclid(360);
        }
        cur = dict
            .get(b"Parent")
            .ok()
            .and_then(|o| o.as_reference().ok());
    }
    0
}

fn extract_named_rect(doc: &lopdf::Document, dict: &Dictionary, key: &[u8]) -> Option<[f32; 4]> {
    let arr = resolve_array(doc, dict, key).ok()?;
    parse_rect_array(&arr)
}

fn extract_rect(dict: &Dictionary) -> Option<[f32; 4]> {
    let arr = dict.get(b"Rect").ok()?.as_array().ok()?;
    parse_rect_array(arr)
}

fn parse_rect_array(arr: &[Object]) -> Option<[f32; 4]> {
    if arr.len() < 4 {
        return None;
    }
    let to_f32 = |o: &Object| -> Option<f32> {
        match o {
            Object::Real(v) => Some(*v as f32),
            Object::Integer(v) => Some(*v as f32),
            _ => None,
        }
    };
    Some([
        to_f32(&arr[0])?,
        to_f32(&arr[1])?,
        to_f32(&arr[2])?,
        to_f32(&arr[3])?,
    ])
}

fn resolve_dict(doc: &lopdf::Document, dict: &Dictionary, key: &[u8]) -> Result<Dictionary, ()> {
    match dict.get(key) {
        Ok(Object::Dictionary(d)) => Ok(d.clone()),
        Ok(Object::Reference(id)) => doc.get_dictionary(*id).cloned().map_err(|_| ()),
        _ => Err(()),
    }
}

fn resolve_array(doc: &lopdf::Document, dict: &Dictionary, key: &[u8]) -> Result<Vec<Object>, ()> {
    match dict.get(key) {
        Ok(Object::Array(a)) => Ok(a.clone()),
        Ok(Object::Reference(id)) => doc
            .get_object(*id)
            .ok()
            .and_then(|o| o.as_array().ok())
            .cloned()
            .ok_or(()),
        _ => Err(()),
    }
}

fn decode_pdf_value_or_name(obj: &Object) -> Option<String> {
    match obj {
        Object::Name(bytes) => Some(String::from_utf8_lossy(bytes).into_owned()),
        Object::String(_, _) => decode_pdf_string(obj),
        _ => None,
    }
}

fn decode_pdf_string(obj: &Object) -> Option<String> {
    let Object::String(bytes, _) = obj else {
        return None;
    };
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let units: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[hi, lo]| u16::from_be_bytes([hi, lo]))
            .collect();
        return Some(String::from_utf16_lossy(&units));
    }
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return Some(String::from_utf8_lossy(&bytes[3..]).into_owned());
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return Some(s.to_string());
    }
    // PDFDocEncoding / ISO-8859-1 fallback.
    Some(bytes.iter().map(|&b| char::from(b)).collect())
}

fn encode_pdf_text_value(value: &str) -> Object {
    if value.is_ascii() {
        Object::String(value.as_bytes().to_vec(), StringFormat::Literal)
    } else {
        // UTF-16BE with BOM (`FE FF`) is universally supported across PDF 1.4..2.0 AcroForm viewers.
        let mut bytes = vec![0xFE, 0xFF];
        for unit in value.encode_utf16() {
            bytes.extend_from_slice(&unit.to_be_bytes());
        }
        Object::String(bytes, StringFormat::Hexadecimal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalized_coords_map_bottom_left_correctly() {
        let (x, y) = normalized_ui_to_pdf_points(0.5, 0.25, 595.0, 842.0);
        assert!((x - 297.5).abs() < 0.01);
        assert!((y - 631.5).abs() < 0.01);
    }
}

