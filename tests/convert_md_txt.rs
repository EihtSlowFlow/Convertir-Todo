use axum::{
    body::Body,
    http::{Method, Request, StatusCode, header},
};
use http_body_util::BodyExt;
use serde_json::Value;
use text_converter::ir::{Block, Document};
use text_converter::pipeline::{ConversionOptions, FormatRegistry, TxtLinkStyle};
use text_converter::server::{ServerConfig, build_router};
use tower::ServiceExt;

const SPANISH_MD: &str = include_str!("fixtures/spanish_sample.md");

#[test]
fn spanish_markdown_converts_to_txt_docs_preserving_structure_and_diacritics() {
    let registry = FormatRegistry::new();
    let mut opts = ConversionOptions::default();
    opts.txt_docs.max_width = 80;
    opts.txt_docs.link_style = TxtLinkStyle::Footnotes;

    let res = registry
        .convert(
            SPANISH_MD.as_bytes(),
            Some("md"),
            "txt_docs",
            Some("spanish_sample.md"),
            &opts,
        )
        .expect("md -> txt_docs succeeds");

    let output = String::from_utf8(res.bytes).expect("valid UTF-8 output");

    // UTF-8 without BOM and LF line endings.
    assert!(!output.starts_with('\u{FEFF}'));
    assert!(!output.contains('\r'));

    // H1 uppercase + `=` underline, H2 + `-` underline, H3 `###` prefix.
    assert!(output.contains("ESPECIFICACIÓN DE CONVERSIÓN EN ESPAÑOL\n==="));
    assert!(output.contains("Lista de Verificación\n---------------------"));
    assert!(output.contains("### Bloque de Código con Comillas Invertidas"));

    // Diacritics preserved verbatim.
    for token in ["ñ", "á", "é", "í", "ó", "ú", "ü", "¿Cómo", "¡atención!", "—sin perder"] {
        assert!(output.contains(token), "missing token '{token}' in:\n{output}");
    }

    // Aligned monospace table with header separator `===`.
    assert!(output.contains("+==="));
    assert!(output.contains("| `ir::encoding`"));

    // Footnote reference rendered cleanly at the end.
    assert!(output.contains("Documentación Local [1]"));
    assert!(output.contains("[1] https://example.org/docs/guia-completa"));

    // Dynamic 4-backtick code fence preserved around nested triple backticks.
    assert!(output.contains("````markdown"));
    assert!(output.contains("println!(\"¡Hola, año 2026!\");"));
}

#[test]
fn spanish_markdown_converts_to_txt_raw_without_decorative_rules() {
    let registry = FormatRegistry::new();
    let res = registry
        .convert(
            SPANISH_MD.as_bytes(),
            Some("md"),
            "txt_raw",
            None,
            &ConversionOptions::default(),
        )
        .expect("md -> txt_raw succeeds");

    let output = String::from_utf8(res.bytes).expect("valid UTF-8");
    assert!(!output.contains("===="));
    assert!(!output.contains("+---"));
    assert!(output.contains("Especificación de Conversión en Español"));
    assert!(output.contains("¡Hola, año 2026!"));
    assert!(res.warnings.iter().any(|w| w.contains("table")));
}

#[test]
fn markdown_round_trip_preserves_ir_semantics_and_frontmatter() {
    let registry = FormatRegistry::new();
    let opts = ConversionOptions::default();

    let first = registry
        .convert(SPANISH_MD.as_bytes(), Some("md"), "md", None, &opts)
        .expect("first md -> md");
    let first_str = String::from_utf8(first.bytes.clone()).expect("valid UTF-8");
    assert!(first_str.starts_with("---\ntitle: Informe Técnico de Evaluación"));
    assert!(first_str.contains("author: Ramiro Núñez"));
    assert!(first_str.contains("````markdown"));

    // Re-read generated Markdown and assert structural invariants.
    let second = registry
        .convert(&first.bytes, Some("md"), "txt_docs", None, &opts)
        .expect("second md -> txt_docs");
    let docs_str = String::from_utf8(second.bytes).expect("valid UTF-8");
    assert!(docs_str.contains("TABLA DE MÉTRICAS") || docs_str.contains("Tabla de Métricas"));
    assert!(docs_str.contains("ir::encoding"));
}

#[test]
fn txt_docs_round_trip_recovers_headings_lists_and_tables() {
    let registry = FormatRegistry::new();
    let opts = ConversionOptions::default();

    let txt_docs = registry
        .convert(SPANISH_MD.as_bytes(), Some("md"), "txt_docs", None, &opts)
        .expect("md -> txt_docs");

    let back_to_md = registry
        .convert(&txt_docs.bytes, Some("txt_docs"), "md", None, &opts)
        .expect("txt_docs -> md");

    let md_out = String::from_utf8(back_to_md.bytes).expect("valid UTF-8");
    assert!(md_out.contains("# ESPECIFICACIÓN DE CONVERSIÓN EN ESPAÑOL"));
    assert!(md_out.contains("## Lista de Verificación"));
    assert!(md_out.contains("- [x] Validar normalización Unicode NFC sin BOM."));
    // Literal backticks from plain text are escaped cleanly by MarkdownWriter; table structure is preserved.
    assert!(md_out.contains("| --- | --- | --- |"));
    assert!(md_out.contains("ir::encoding"));
    assert!(md_out.contains("Tablas alineadas y ajuste a 80 columnas"));
}

#[test]
fn unsupported_format_is_rejected_cleanly() {
    let registry = FormatRegistry::new();
    let err = registry
        .convert(b"hello", Some("md"), "unknown_fmt", None, &ConversionOptions::default())
        .unwrap_err();
    assert!(err.to_string().contains("unsupported target format"));

    let doc = Document::default();
    assert!(doc.blocks.is_empty());
    let _ = Block::PageBreak;
}

#[tokio::test]
async fn http_formats_and_convert_endpoints_work_end_to_end() {
    let app = build_router(&ServerConfig::default());

    // 1. Check GET /api/formats
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/formats")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(resp.status(), StatusCode::OK);
    let body = resp.into_body().collect().await.expect("body").to_bytes();
    let json: Value = serde_json::from_slice(&body).expect("json");
    let ids: Vec<&str> = json["formats"]
        .as_array()
        .expect("formats array")
        .iter()
        .filter_map(|f| f["id"].as_str())
        .collect();
    assert!(ids.contains(&"md"));
    assert!(ids.contains(&"txt_docs"));
    assert!(ids.contains(&"txt_raw"));

    // 2. Check POST /api/convert (multipart upload of Spanish Markdown -> txt_docs)
    let boundary = "----TextConverterBoundary123";
    let multipart_body = format!(
        "--{boundary}\r\n\
         Content-Disposition: form-data; name=\"target_format\"\r\n\r\n\
         txt_docs\r\n\
         --{boundary}\r\n\
         Content-Disposition: form-data; name=\"file\"; filename=\"../informe ñ.md\"\r\n\
         Content-Type: text/markdown\r\n\r\n\
         {SPANISH_MD}\r\n\
         --{boundary}--\r\n"
    );

    let convert_resp = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/convert")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(multipart_body))
                .expect("convert request"),
        )
        .await
        .expect("convert response");

    assert_eq!(convert_resp.status(), StatusCode::OK);
    let cd = convert_resp
        .headers()
        .get(header::CONTENT_DISPOSITION)
        .and_then(|v| v.to_str().ok())
        .expect("content-disposition");
    // Path traversal stripped from filename.
    assert!(!cd.contains(".."));
    assert!(cd.ends_with(".txt\""));

    let out_bytes = convert_resp
        .into_body()
        .collect()
        .await
        .expect("bytes")
        .to_bytes();
    let out_str = String::from_utf8(out_bytes.to_vec()).expect("UTF-8");
    assert!(out_str.contains("ESPECIFICACIÓN DE CONVERSIÓN EN ESPAÑOL"));
    assert!(out_str.contains("ñ"));
}
