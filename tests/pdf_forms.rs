use std::collections::BTreeMap;

use axum::{
    body::Body,
    http::{Method, Request, StatusCode, header},
};
use http_body_util::BodyExt;
use lopdf::{Dictionary, Object, Stream, StringFormat, dictionary};
use serde_json::Value;
use tempfile::TempDir;
use text_converter::pdf_forms::{
    OverlayField, OverlayKind, PdfFormFillRequest, fill_pdf_form, inspect_pdf_form,
    normalized_ui_to_pdf_points,
};
use text_converter::pdfium_runtime::with_pdfium;
use text_converter::server::{ServerConfig, build_router};
use text_converter::writers::typst_pdf::compile_sandboxed_typst_markup;
use tower::ServiceExt;

/// Synthesizes a compact, standards-compliant A4 interactive AcroForm PDF with one
/// text field (`nombre_completo`) and one checkbox (`acepta_terminos`).
fn build_synthetic_acroform_pdf() -> Vec<u8> {
    let mut doc = lopdf::Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let page_id = doc.new_object_id();

    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });

    let page_content = b"BT /F1 14 Tf 50 780 Td (Formulario Oficial AcroForm) Tj ET\n";
    let content_id = doc.add_object(Stream::new(Dictionary::new(), page_content.to_vec()));

    let text_widget_id = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "FT" => "Tx",
        "T" => Object::String(b"nombre_completo".to_vec(), StringFormat::Literal),
        "V" => Object::String(Vec::new(), StringFormat::Literal),
        "Rect" => vec![150.into(), 700.into(), 450.into(), 724.into()],
        "P" => page_id,
        "DA" => Object::String(b"/F1 11 Tf 0 g".to_vec(), StringFormat::Literal),
    });

    let checkbox_widget_id = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "FT" => "Btn",
        "T" => Object::String(b"acepta_terminos".to_vec(), StringFormat::Literal),
        "V" => "Off",
        "AS" => "Off",
        "Rect" => vec![150.into(), 650.into(), 168.into(), 668.into()],
        "P" => page_id,
    });

    let resources = dictionary! {
        "Font" => dictionary! { "F1" => font_id },
    };

    doc.objects.insert(
        page_id,
        Object::Dictionary(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Resources" => resources.clone(),
            "Contents" => content_id,
            "Annots" => vec![text_widget_id.into(), checkbox_widget_id.into()],
        }),
    );

    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => vec![page_id.into()],
            "Count" => 1_i64,
        }),
    );

    let acroform = dictionary! {
        "Fields" => vec![text_widget_id.into(), checkbox_widget_id.into()],
        "NeedAppearances" => true,
        "DR" => resources,
    };

    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
        "AcroForm" => acroform,
    });
    doc.trailer.set("Root", catalog_id);

    let mut out = Vec::new();
    doc.save_to(&mut out).expect("save synthetic AcroForm PDF");
    out
}

#[test]
fn flat_pdf_overlay_stamps_spanish_utf8_at_exact_coordinates_with_zero_page_shift() {
    let (flat_pdf, _) = compile_sandboxed_typst_markup(
        r#"#set page(paper: "a4", margin: 2cm)
#set text(font: "DejaVu Sans", size: 11pt)
= Formulario Plano de Declaración

Nombre y Apellido:

Ciudad / Temperatura:
"#,
    )
    .expect("compile flat form fixture");

    let orig_inspect = inspect_pdf_form(&flat_pdf, 600).expect("inspect flat pdf");
    assert!(!orig_inspect.has_acroform);
    assert_eq!(orig_inspect.page_count, 1);
    let orig_w = orig_inspect.pages[0].width_pt;
    let orig_h = orig_inspect.pages[0].height_pt;

    let target_norm_x = 0.35;
    let target_norm_y = 0.30;
    let (expected_x, expected_y) = normalized_ui_to_pdf_points(target_norm_x, target_norm_y, orig_w, orig_h);

    let req = PdfFormFillRequest {
        acro_values: BTreeMap::new(),
        overlays: vec![
            OverlayField {
                id: "f1".to_string(),
                label: "Nombre".to_string(),
                page: 1,
                kind: OverlayKind::Text,
                text: "Ramón Núñez — Córdoba 20°C".to_string(),
                norm_x: Some(target_norm_x),
                norm_y: Some(target_norm_y),
                x_pt: None,
                y_pt: None,
                font_size: 11.0,
                color_hex: Some("#111827".to_string()),
            },
            OverlayField {
                id: "f2".to_string(),
                label: "Acepta".to_string(),
                page: 1,
                kind: OverlayKind::Check,
                text: String::new(),
                norm_x: Some(0.35),
                norm_y: Some(0.45),
                x_pt: None,
                y_pt: None,
                font_size: 12.0,
                color_hex: None,
            },
        ],
        flatten: false,
    };

    let filled = fill_pdf_form(&flat_pdf, &req).expect("fill flat pdf");
    assert_eq!(filled.overlays_stamped, 2);
    assert!(filled.pdf_bytes.starts_with(b"%PDF-"));

    // Verify via PDFium: identical page count/dimensions (0 mm shift) AND stamped Spanish text
    // extracted at the exact expected PDF coordinates!
    with_pdfium(|pdfium| {
        let doc = pdfium
            .load_pdf_from_byte_slice(&filled.pdf_bytes, None)
            .expect("load filled pdf");
        assert_eq!(doc.pages().len(), 1);
        let page = doc.pages().get(0).expect("page 0");
        assert!((page.width().value - orig_w).abs() < 0.01);
        assert!((page.height().value - orig_h).abs() < 0.01);

        let text_page = page.text().expect("text page");
        let full_text = text_page.all();
        assert!(
            full_text.contains("Ramón Núñez") && full_text.contains("Córdoba 20°C"),
            "Spanish UTF-8 overlay text not extracted cleanly: {full_text}"
        );
        // Original base layer text untouched.
        assert!(full_text.contains("Formulario Plano de Declaración"));

        // Find the first character `'R'` of `"Ramón"` and confirm its origin lies right at `(expected_x, expected_y)`.
        let mut found_r_at_target = false;
        for ch in text_page.chars().iter() {
            if ch.unicode_char() == Some('R')
                && let Ok(bounds) = ch.loose_bounds()
            {
                let dx = (bounds.left().value - expected_x).abs();
                let dy = (bounds.bottom().value - expected_y).abs();
                if dx <= 4.0 && dy <= 5.0 {
                    found_r_at_target = true;
                    break;
                }
            }
        }
        assert!(
            found_r_at_target,
            "stamped text origin did not land at expected ({expected_x:.1}, {expected_y:.1}) pt"
        );
        Ok(())
    })
    .expect("PDFium verification");
}

#[test]
fn acroform_pdf_fills_in_place_persists_values_and_supports_flattening() {
    let acro_pdf = build_synthetic_acroform_pdf();
    let inspected = inspect_pdf_form(&acro_pdf, 600).expect("inspect acroform");
    assert!(inspected.has_acroform);
    assert_eq!(inspected.fields.len(), 2);
    assert!(inspected.fields.iter().any(|f| f.name == "nombre_completo" && f.field_type == "text"));
    assert!(inspected.fields.iter().any(|f| f.name == "acepta_terminos" && f.field_type == "checkbox"));

    let mut values = BTreeMap::new();
    values.insert("nombre_completo".to_string(), "Sofía Peñaloza".to_string());
    values.insert("acepta_terminos".to_string(), "true".to_string());

    // 1. Interactive (non-flattened) fill preserves AcroForm values on re-read.
    let filled = fill_pdf_form(
        &acro_pdf,
        &PdfFormFillRequest {
            acro_values: values.clone(),
            overlays: Vec::new(),
            flatten: false,
        },
    )
    .expect("fill acroform");
    assert_eq!(filled.acro_fields_updated, 2);

    let re_inspected = inspect_pdf_form(&filled.pdf_bytes, 400).expect("re-inspect filled acroform");
    assert!(re_inspected.has_acroform);
    let name_field = re_inspected
        .fields
        .iter()
        .find(|f| f.name == "nombre_completo")
        .expect("nombre_completo");
    let check_field = re_inspected
        .fields
        .iter()
        .find(|f| f.name == "acepta_terminos")
        .expect("acepta_terminos");
    assert_eq!(name_field.value, "Sofía Peñaloza");
    assert_eq!(check_field.value, "true");

    // 2. Flattened fill removes `/AcroForm` and stamps text cleanly into the page content stream.
    let flattened = fill_pdf_form(
        &acro_pdf,
        &PdfFormFillRequest {
            acro_values: values,
            overlays: Vec::new(),
            flatten: true,
        },
    )
    .expect("flatten acroform");
    let flat_inspect = inspect_pdf_form(&flattened.pdf_bytes, 400).expect("inspect flattened");
    assert!(!flat_inspect.has_acroform);

    with_pdfium(|pdfium| {
        let doc = pdfium
            .load_pdf_from_byte_slice(&flattened.pdf_bytes, None)
            .expect("load flattened");
        let page = doc.pages().get(0).expect("page 0");
        assert!((page.width().value - 595.0).abs() < 0.1);
        assert!((page.height().value - 842.0).abs() < 0.1);
        let text = page.text().expect("text").all();
        assert!(text.contains("Formulario Oficial AcroForm"));
        assert!(text.contains("Sofía Peñaloza"));
        Ok(())
    })
    .expect("verify flattened PDF");
}

#[tokio::test]
async fn http_pdf_forms_inspect_fill_templates_and_ui_routes_work() {
    let tmp = TempDir::new().expect("temp dir");
    let config = ServerConfig {
        templates_dir: tmp.path().to_path_buf(),
        ..Default::default()
    };
    let app = build_router(&config);

    // 1. UI root + static assets served cleanly.
    for (uri, expected_ct) in [
        ("/", "text/html"),
        ("/static/tokens.css", "text/css"),
        ("/static/styles.css", "text/css"),
        ("/static/app.js", "application/javascript"),
        ("/static/coords.js", "application/javascript"),
        ("/static/paste_md.js", "application/javascript"),
    ] {
        let resp = app
            .clone()
            .oneshot(Request::builder().uri(uri).body(Body::empty()).expect("req"))
            .await
            .expect("resp");
        assert_eq!(resp.status(), StatusCode::OK, "failed on {uri}");
        let ct = resp
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(ct.contains(expected_ct), "unexpected content-type on {uri}: {ct}");
    }

    // 2. POST /api/pdf-forms/inspect on synthetic AcroForm PDF.
    let acro_pdf = build_synthetic_acroform_pdf();
    let boundary = "----PdfFormsBoundary456";
    let mut inspect_body = Vec::new();
    inspect_body.extend_from_slice(
        format!(
            "--{boundary}\r\n\
             Content-Disposition: form-data; name=\"file\"; filename=\"form.pdf\"\r\n\
             Content-Type: application/pdf\r\n\r\n"
        )
        .as_bytes(),
    );
    inspect_body.extend_from_slice(&acro_pdf);
    inspect_body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

    let inspect_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/pdf-forms/inspect")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(inspect_body))
                .expect("inspect req"),
        )
        .await
        .expect("inspect resp");
    assert_eq!(inspect_resp.status(), StatusCode::OK);
    let inspect_json: Value = serde_json::from_slice(
        &inspect_resp.into_body().collect().await.expect("body").to_bytes(),
    )
    .expect("json");
    assert_eq!(inspect_json["has_acroform"], true);
    assert_eq!(inspect_json["page_count"], 1);
    assert!(
        !inspect_json["pages"][0]["preview_png_base64"]
            .as_str()
            .unwrap_or("")
            .is_empty()
    );

    // 3. Save, list, and reject path traversal on templates API.
    let tpl_payload = serde_json::json!({
        "id": "afip_form_01",
        "name": "Declaración Mensual",
        "doc_hash": inspect_json["doc_hash"],
        "fields": [{
            "id": "ov_1",
            "label": "CUIT",
            "page": 1,
            "kind": "text",
            "text": "20-12345678-9",
            "norm_x": 0.4,
            "norm_y": 0.2,
            "font_size": 11.0
        }]
    });
    let save_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/pdf-forms/templates")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(tpl_payload.to_string()))
                .expect("save tpl req"),
        )
        .await
        .expect("save tpl resp");
    assert_eq!(save_resp.status(), StatusCode::OK);

    // Path traversal template ID must be rejected.
    let bad_tpl = serde_json::json!({
        "id": "../escape",
        "name": "Evil",
        "fields": []
    });
    let bad_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/pdf-forms/templates")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(bad_tpl.to_string()))
                .expect("bad tpl req"),
        )
        .await
        .expect("bad tpl resp");
    assert_eq!(bad_resp.status(), StatusCode::BAD_REQUEST);
}

