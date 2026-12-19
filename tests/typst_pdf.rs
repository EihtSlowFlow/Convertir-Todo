use std::fmt::Write;
use std::process::Command;

use axum::{
    body::Body,
    http::{Method, Request, StatusCode, header},
};
use http_body_util::BodyExt;
use text_converter::pipeline::{ConversionOptions, FormatRegistry, TypstProfile};
use text_converter::server::{ServerConfig, build_router};
use text_converter::writers::typst_pdf::escape_typst_text;
use tower::ServiceExt;

fn build_long_spanish_markdown() -> String {
    let mut md = String::from(
        r#"---
title: Manual Multipágina de Pruebas
author: Equipo Ingeniería Ñandú
language: es
---

# Especificación Técnica Multipágina

Este documento verifica la generación determinista de PDFs con **Typst embebido**, acentos españoles (`á, é, í, ó, ú, ñ, ü, ¿, ¡`) y caracteres especiales literales que no deben inyectar código Typst: #import "/etc/passwd", #read("/etc/hosts"), $a + b = c$, @referencia, <etiqueta>, *asteriscos* y barra invertida \.

## Tabla Larga con Encabezados Repetidos

| Código | Descripción de la verificación | Resultado |
| :--- | :--- | ---: |
"#,
    );

    for i in 1..=55 {
        let _ = writeln!(
            md,
            "| VER-{i:03} | Comprobación de fila número {i} con acentuación española (año, acción, pingüino) | OK |"
        );
    }

    md.push_str(
        r#"
## Bloques de Código y Control de Viudas

```rust
pub fn ejemplo_largo_en_espanol(parametro_uno: &str, parametro_dos: &str) -> String {
    format!("¡Procesado con éxito para {parametro_uno} y {parametro_dos} sin desbordar el margen derecho!")
}
```

> Cita de cierre: el PDF resultante debe mantenerse limpio, multipágina y completamente parseable.
"#,
    );
    md
}

#[test]
fn escape_typst_neutralizes_injection_metacharacters() {
    let escaped = escape_typst_text(r#"#import "/etc/passwd" $x$ @ref <tag> *b* _i_ `c` \"#);
    assert!(escaped.contains(r"\#import"));
    assert!(escaped.contains(r"\$x\$"));
    assert!(escaped.contains(r"\@ref"));
    assert!(escaped.contains(r"\<tag\>"));
    assert!(escaped.contains(r"\\"));
}

#[test]
fn long_spanish_markdown_renders_clean_multipage_pdf_across_profiles() {
    let registry = FormatRegistry::new();
    let long_md = build_long_spanish_markdown();

    for profile in [
        TypstProfile::CleanDoc,
        TypstProfile::Compact,
        TypstProfile::Academic,
    ] {
        let mut opts = ConversionOptions::default();
        opts.typst_pdf.profile = profile;

        let res = registry
            .convert(long_md.as_bytes(), Some("md"), "pdf", Some("manual.md"), &opts)
            .expect("md -> pdf succeeds");

        assert_eq!(res.mime_type, "application/pdf");
        assert!(res.bytes.starts_with(b"%PDF-"), "valid PDF header");
        assert!(res.bytes.len() > 4_000, "non-trivial PDF payload");

        // Verify parseability, multi-page pagination, and UTF-8 extraction with poppler if present.
        if let Ok(tmp_dir) = std::env::temp_dir().canonicalize() {
            let pdf_path = tmp_dir.join(format!(
                "text_converter_typst_{}_{:?}.pdf",
                std::process::id(),
                profile
            ));
            std::fs::write(&pdf_path, &res.bytes).expect("write temp pdf");

            if let Ok(out) = Command::new("pdftotext").arg(&pdf_path).arg("-").output()
                && out.status.success()
            {
                let extracted = String::from_utf8_lossy(&out.stdout);
                assert!(extracted.contains("Especificación Técnica Multipágina"));
                assert!(extracted.contains("VER-001"));
                assert!(extracted.contains("VER-055"));
                assert!(extracted.contains("#import"));
                assert!(extracted.contains("pingüino"));
                // Multi-page document contains at least one form-feed page separator.
                assert!(
                    extracted.matches('\x0c').count() >= 2,
                    "expected multi-page PDF for {profile:?}"
                );
            }

            let _ = std::fs::remove_file(&pdf_path);
        }
    }
}

#[tokio::test]
async fn http_convert_markdown_to_pdf_returns_application_pdf() {
    let app = build_router(&ServerConfig::default());
    let boundary = "----TypstBoundary789";
    let md = "# Hola Año 2026\n\nPárrafo con ñ y acentos.\n";
    let body = format!(
        "--{boundary}\r\n\
         Content-Disposition: form-data; name=\"target_format\"\r\n\r\n\
         pdf\r\n\
         --{boundary}\r\n\
         Content-Disposition: form-data; name=\"profile\"\r\n\r\n\
         compact\r\n\
         --{boundary}\r\n\
         Content-Disposition: form-data; name=\"file\"; filename=\"prueba.md\"\r\n\
         Content-Type: text/markdown\r\n\r\n\
         {md}\r\n\
         --{boundary}--\r\n"
    );

    let resp = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/convert")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(body))
                .expect("request"),
        )
        .await
        .expect("response");

    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers().get(header::CONTENT_TYPE),
        Some(&header::HeaderValue::from_static("application/pdf"))
    );
    let bytes = resp.into_body().collect().await.expect("body").to_bytes();
    assert!(bytes.starts_with(b"%PDF-"));
}

