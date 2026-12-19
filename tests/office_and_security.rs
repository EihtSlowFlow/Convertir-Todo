use std::io::{Cursor, Write as _};

use axum::{
    body::Body,
    http::{Method, Request, StatusCode, header},
};
use http_body_util::BodyExt;
use serde_json::Value;
use text_converter::bridges::external_tool_status;
use text_converter::pipeline::{ConversionOptions, FormatRegistry};
use text_converter::security::{sniff_format_from_bytes, validate_zip_container};
use text_converter::server::{ServerConfig, build_router};
use tower::ServiceExt;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

const SPANISH_MD: &str = include_str!("fixtures/spanish_sample.md");

#[test]
fn html_reader_sanitizes_xss_and_round_trips_semantic_structure() {
    let hostile_html = r#"<!DOCTYPE html>
<html lang="es">
<head><title>Informe Seguro</title><script>alert("xss")</script></head>
<body>
  <h1>Título Principal con Ñ</h1>
  <p>Texto con <strong>negrita</strong>, <em>énfasis</em> y <a href="javascript:alert(1)">enlace peligroso</a> + <a href="https://example.org/ok">enlace seguro</a>.</p>
  <img src="x" onerror="alert(2)" alt="foto">
  <table>
    <thead><tr><th>Columna A</th><th>Columna B</th></tr></thead>
    <tbody><tr><td>Año 2026</td><td>Éxito</td></tr></tbody>
  </table>
  <pre><code class="language-rust">fn main() { println!("hola"); }</code></pre>
</body>
</html>"#;

    let registry = FormatRegistry::new();
    let opts = ConversionOptions::default();

    // Auto-detect HTML via magic bytes (no source_format or filename).
    assert_eq!(sniff_format_from_bytes(hostile_html.as_bytes()), Some("html"));

    let md_res = registry
        .convert(hostile_html.as_bytes(), None, "md", None, &opts)
        .expect("html -> md succeeds");
    let md = String::from_utf8(md_res.bytes).expect("UTF-8");

    assert!(!md.contains("alert("));
    assert!(!md.contains("javascript:"));
    assert!(!md.contains("onerror"));
    assert!(md.contains("# Título Principal con Ñ"));
    assert!(md.contains("**negrita**"));
    assert!(md.contains("[enlace seguro](https://example.org/ok)"));
    assert!(md.contains("| Columna A | Columna B |"));
    assert!(md.contains("Año 2026"));

    // HTML writer strictly escapes literal angle brackets and quotes from untrusted text.
    let injection_txt = "Texto literal: <script>alert(1)</script> & \"comillas\".\n";
    let html_res = registry
        .convert(injection_txt.as_bytes(), Some("txt_raw"), "html", None, &opts)
        .expect("txt_raw -> html succeeds");
    let html = String::from_utf8(html_res.bytes).expect("UTF-8");
    assert!(!html.contains("<script>alert(1)</script>"));
    assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    assert!(html.contains("&amp; &quot;comillas&quot;"));
}

#[test]
fn docx_native_round_trip_and_magic_byte_sniffing_preserve_spanish_and_tables() {
    let registry = FormatRegistry::new();
    let opts = ConversionOptions::default();

    let docx_res = registry
        .convert(SPANISH_MD.as_bytes(), Some("md"), "docx", Some("informe.md"), &opts)
        .expect("md -> docx succeeds");
    assert_eq!(
        docx_res.mime_type,
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
    );
    // ZIP PK header + structural DOCX sniffing without filename or explicit source_format.
    assert!(docx_res.bytes.starts_with(b"PK\x03\x04"));
    assert_eq!(sniff_format_from_bytes(&docx_res.bytes), Some("docx"));

    // Verify native DOCX tables emit visible borders (sz="6"), cell margins, header shading,
    // and proportional non-empty column grid widths for Google Docs / Word / LibreOffice.
    let mut docx_zip = zip::ZipArchive::new(Cursor::new(&docx_res.bytes)).expect("valid docx zip");
    let mut doc_xml = String::new();
    std::io::Read::read_to_string(
        &mut docx_zip.by_name("word/document.xml").expect("document.xml"),
        &mut doc_xml,
    )
    .expect("read document.xml");
    assert!(doc_xml.contains("<w:gridCol"), "expected explicit table column grid");
    assert!(doc_xml.contains("<w:tcBorders>"), "expected explicit cell borders for Google Docs");
    assert!(doc_xml.contains(r#"w:sz="6""#), "expected visible 0.75pt table borders");
    assert!(doc_xml.contains("EEF2F6"), "expected shaded header row");
    assert!(doc_xml.contains("<w:tblCellMar>"), "expected cell padding");

    let md_back = registry
        .convert(&docx_res.bytes, None, "md", None, &opts)
        .expect("docx -> md succeeds via magic-byte detection");
    let md_text = String::from_utf8(md_back.bytes).expect("UTF-8");
    assert!(md_text.contains("# Especificación de Conversión en Español"));
    assert!(md_text.contains("## Lista de Verificación"));
    assert!(md_text.contains("| **Módulo** | **Descripción detallada** | **Estado** |"));
    assert!(md_text.contains("| --- | --- | --- |"));
    assert!(md_text.contains("ir::encoding"));
    assert!(md_text.contains("¡Hola, año 2026!"));
}

#[test]
fn zip_bomb_and_archive_path_traversal_are_rejected() {
    // 1. High-ratio zip-bomb (4 MiB of zeros compresses to ~4 KiB -> ratio ~1000x > 120x).
    let mut bomb_cursor = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut bomb_cursor);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        writer.start_file("word/document.xml", opts).expect("start bomb entry");
        let zeros = vec![b'A'; 4 * 1024 * 1024];
        writer.write_all(&zeros).expect("write bomb payload");
        writer.finish().expect("finish bomb zip");
    }
    let bomb_bytes = bomb_cursor.into_inner();
    let bomb_err = validate_zip_container(&bomb_bytes).unwrap_err();
    assert!(
        bomb_err.to_string().contains("zip-bomb") || bomb_err.to_string().contains("limit"),
        "expected zip-bomb rejection, got: {bomb_err}"
    );

    // 2. Archive member path traversal (`../evil.xml`).
    let mut traversal_cursor = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut traversal_cursor);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        writer.start_file("../evil.xml", opts).expect("start traversal entry");
        writer.write_all(b"<evil/>").expect("write");
        writer.finish().expect("finish zip");
    }
    let trav_err = validate_zip_container(&traversal_cursor.into_inner()).unwrap_err();
    assert!(
        trav_err.to_string().contains("path traversal"),
        "expected path traversal rejection, got: {trav_err}"
    );
}

#[tokio::test]
async fn full_eight_format_matrix_and_optional_bridge_status_work_cleanly() {
    let app = build_router(&ServerConfig::default());

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/formats")
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(resp.status(), StatusCode::OK);
    let body = resp.into_body().collect().await.expect("body").to_bytes();
    let json: Value = serde_json::from_slice(&body).expect("json");
    let ids: Vec<&str> = json["formats"]
        .as_array()
        .expect("formats array")
        .iter()
        .filter_map(|f| f["id"].as_str())
        .collect();

    for expected in ["md", "txt_docs", "txt_raw", "pdf", "html", "docx", "odt", "rtf"] {
        assert!(ids.contains(&expected), "missing format '{expected}' in {ids:?}");
    }

    // Verify ODT conversion returns 501 Not Implemented cleanly if pandoc/libreoffice are absent,
    // or 200 OK if installed.
    let boundary = "----BridgeBoundary999";
    let multipart = format!(
        "--{boundary}\r\n\
         Content-Disposition: form-data; name=\"target_format\"\r\n\r\n\
         odt\r\n\
         --{boundary}\r\n\
         Content-Disposition: form-data; name=\"text\"\r\n\r\n\
         # Prueba ODT\n\nContenido español.\r\n\
         --{boundary}--\r\n"
    );

    let odt_resp = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/convert")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(multipart))
                .expect("odt req"),
        )
        .await
        .expect("odt resp");

    let tools = external_tool_status();
    if tools.pandoc || tools.libreoffice {
        assert_eq!(odt_resp.status(), StatusCode::OK);
        let odt_bytes = odt_resp
            .into_body()
            .collect()
            .await
            .expect("odt body")
            .to_bytes();
        assert_eq!(sniff_format_from_bytes(&odt_bytes), Some("odt"));

        // Verify ODT -> MD and MD -> RTF -> MD round-trips through the Pandoc/LibreOffice bridge.
        let registry = FormatRegistry::new();
        let opts = ConversionOptions::default();
        let odt_back = registry
            .convert(&odt_bytes, None, "md", None, &opts)
            .expect("odt -> md succeeds");
        let odt_md = String::from_utf8(odt_back.bytes).expect("UTF-8");
        assert!(odt_md.contains("Prueba ODT"));
        assert!(odt_md.contains("Contenido español"));

        let rtf_res = registry
            .convert(SPANISH_MD.as_bytes(), Some("md"), "rtf", None, &opts)
            .expect("md -> rtf succeeds");
        assert_eq!(sniff_format_from_bytes(&rtf_res.bytes), Some("rtf"));
        let rtf_back = registry
            .convert(&rtf_res.bytes, None, "md", None, &opts)
            .expect("rtf -> md succeeds");
        let rtf_md = String::from_utf8(rtf_back.bytes).expect("UTF-8");
        assert!(rtf_md.contains("Especificación de Conversión en Español"));
    } else {
        assert_eq!(odt_resp.status(), StatusCode::NOT_IMPLEMENTED);
        let err_json: Value = serde_json::from_slice(
            &odt_resp.into_body().collect().await.expect("body").to_bytes(),
        )
        .expect("error json");
        assert_eq!(err_json["error"]["code"], "tool_unavailable");
    }
}

