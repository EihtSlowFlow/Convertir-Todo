use std::fmt::Write as _;

use text_converter::pdfium_runtime::{is_pdfium_available, with_pdfium};
use text_converter::pipeline::{ConversionOptions, FormatRegistry};
use text_converter::writers::typst_pdf::compile_sandboxed_typst_markup;

const SPANISH_MD: &str = include_str!("fixtures/spanish_sample.md");

/// Builds a compact, valid single-page PDF containing ONLY an embedded RGB image XObject
/// (zero text operators) so PDFium classifies it as a scanned image-only page.
fn wrap_rgb_image_as_scanned_pdf(width: u32, height: u32, rgb_bytes: &[u8]) -> Vec<u8> {
    let mut pdf = Vec::new();
    let mut offsets = Vec::new();

    pdf.extend_from_slice(b"%PDF-1.4\n");

    // 1: Catalog
    offsets.push(pdf.len());
    pdf.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");

    // 2: Pages
    offsets.push(pdf.len());
    pdf.extend_from_slice(b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n");

    // 3: Page (A4 points)
    offsets.push(pdf.len());
    pdf.extend_from_slice(
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /XObject << /Im0 4 0 R >> >> /Contents 5 0 R >>\nendobj\n",
    );

    // 4: Image XObject
    offsets.push(pdf.len());
    let img_header = format!(
        "4 0 obj\n<< /Type /XObject /Subtype /Image /Width {width} /Height {height} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Length {} >>\nstream\n",
        rgb_bytes.len()
    );
    pdf.extend_from_slice(img_header.as_bytes());
    pdf.extend_from_slice(rgb_bytes);
    pdf.extend_from_slice(b"\nendstream\nendobj\n");

    // 5: Page content stream drawing the image across the full page
    let content = b"q\n595 0 0 842 0 0 cm\n/Im0 Do\nQ\n";
    offsets.push(pdf.len());
    let content_header = format!("5 0 obj\n<< /Length {} >>\nstream\n", content.len());
    pdf.extend_from_slice(content_header.as_bytes());
    pdf.extend_from_slice(content);
    pdf.extend_from_slice(b"\nendstream\nendobj\n");

    // Cross-reference table
    let xref_offset = pdf.len();
    let mut xref = format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1);
    for off in &offsets {
        let _ = writeln!(xref, "{off:010} 00000 n ");
    }
    pdf.extend_from_slice(xref.as_bytes());
    let trailer = format!(
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
        offsets.len() + 1
    );
    pdf.extend_from_slice(trailer.as_bytes());
    pdf
}

#[test]
fn two_column_spanish_pdf_with_table_extracts_without_mixing_columns() {
    assert!(
        is_pdfium_available(),
        "libpdfium.so must be available for Paso 4 verification"
    );

    let typst_markup = r#"
#set page(paper: "a4", margin: 2cm)
#set text(font: "DejaVu Sans", size: 10pt, lang: "es")

#text(size: 18pt, weight: "bold")[Informe Técnico de Arquitectura]

#v(0.4cm)

#columns(2, gutter: 24pt)[
  #text(size: 13pt, weight: "bold")[Columna Izquierda]

  COL1INICIO: La extracción geométrica analiza coordenadas exactas para conservar la acentuación española (ñ, á, é, í, ó, ú, ¿cómo estás?) sin mezclar columnas vecinas.

  Este segundo párrafo izquierdo valida la lectura secuencial completa antes de cruzar al bloque derecho del documento. COL1FIN.

  #colbreak()

  #text(size: 13pt, weight: "bold")[Columna Derecha]

  COL2INICIO: Una vez finalizada toda la columna izquierda, el reconstruidor procesa la columna derecha de arriba hacia abajo manteniendo orden lógico.

  También preserva términos técnicos y signos ¡exclamativos! hasta cerrar el análisis. COL2FIN.
]

#v(0.6cm)

#text(size: 13pt, weight: "bold")[Resumen Tabular]

#table(
  columns: (1fr, 1fr, 1fr),
  inset: 6pt,
  [*Componente*], [*Motor*], [*Resultado*],
  [Lectura], [PDFium], [Óptimo],
  [Escritura], [Typst], [Exacto],
)
"#;

    let (pdf_bytes, _) =
        compile_sandboxed_typst_markup(typst_markup).expect("compile 2-col typst fixture");

    let registry = FormatRegistry::new();
    let opts = ConversionOptions::default();

    let md_res = registry
        .convert(&pdf_bytes, Some("pdf"), "md", Some("two_col.pdf"), &opts)
        .expect("pdf -> md succeeds");
    let md = String::from_utf8(md_res.bytes).expect("valid UTF-8");

    // Headings inferred relative to modal body font size.
    assert!(
        md.contains("# Informe Técnico de Arquitectura"),
        "expected H1 in:\n{md}"
    );
    assert!(
        md.contains("## Columna Izquierda") || md.contains("### Columna Izquierda"),
        "expected left heading in:\n{md}"
    );

    // Column reading order invariant: ALL of Column 1 precedes ALL of Column 2.
    let col1_start = md
        .find("COL1INICIO")
        .unwrap_or_else(|| panic!("col1 start missing in:\n{md}"));
    let col1_end = md
        .find("COL1FIN")
        .unwrap_or_else(|| panic!("col1 end missing in:\n{md}"));
    let col2_start = md
        .find("COL2INICIO")
        .unwrap_or_else(|| panic!("col2 start missing in:\n{md}"));
    let col2_end = md
        .find("COL2FIN")
        .unwrap_or_else(|| panic!("col2 end missing in:\n{md}"));
    assert!(
        col1_start < col1_end && col1_end < col2_start && col2_start < col2_end,
        "columns were interleaved! Output:\n{md}"
    );

    // Spanish diacritics preserved.
    assert!(md.contains("acentuación española"));
    assert!(md.contains("¿cómo estás?"));
    assert!(md.contains("Óptimo"));

    // Table extracted as GFM pipe table.
    assert!(md.contains("| --- |"), "expected Markdown table in:\n{md}");
    assert!(md.contains("Componente") && md.contains("PDFium"));

    // Also verify PDF -> txt_docs preserves clean structure.
    let txt_res = registry
        .convert(&pdf_bytes, Some("pdf"), "txt_docs", None, &opts)
        .expect("pdf -> txt_docs succeeds");
    let txt = String::from_utf8(txt_res.bytes).expect("UTF-8");
    assert!(txt.contains("INFORME TÉCNICO DE ARQUITECTURA"));
    assert!(txt.contains("+==="));
}

#[test]
fn round_trip_markdown_to_typst_pdf_to_markdown_preserves_semantic_invariants() {
    let registry = FormatRegistry::new();
    let opts = ConversionOptions::default();

    let pdf_res = registry
        .convert(SPANISH_MD.as_bytes(), Some("md"), "pdf", None, &opts)
        .expect("md -> pdf");
    let md_res = registry
        .convert(&pdf_res.bytes, Some("pdf"), "md", None, &opts)
        .expect("pdf -> md");

    let md_out = String::from_utf8(md_res.bytes).expect("UTF-8");
    assert!(md_out.contains("Especificación de Conversión en Español"));
    assert!(md_out.contains("Lista de Verificación"));
    assert!(md_out.contains("Tabla de Métricas"));
    assert!(md_out.contains("ir::encoding"));
    assert!(md_out.contains("año 2026"));
}

#[test]
fn scanned_image_only_pdf_emits_warning_and_supports_ocr_fallback() {
    // 1. Render a clean high-contrast PDF page via Typst, rasterize to RGB via PDFium,
    //    and re-wrap it as an image-only PDF with zero text layer.
    let (source_pdf, _) = compile_sandboxed_typst_markup(
        r#"#set page(paper: "a4", margin: 3cm)
#set text(font: "DejaVu Sans", size: 22pt, weight: "bold")
SCANNED INVOICE 2026

Total amount verified cleanly.
"#,
    )
    .expect("compile source banner");

    let (img_w, img_h, rgb) = with_pdfium(|pdfium| {
        let doc = pdfium
            .load_pdf_from_byte_slice(&source_pdf, None)
            .expect("load source pdf");
        let page = doc.pages().get(0).expect("first page");
        let png = text_converter::pdfium_runtime::render_page_to_png(&page, 1000)?;
        let decoded = image::load_from_memory(&png).expect("decode png").to_rgb8();
        Ok((decoded.width(), decoded.height(), decoded.into_raw()))
    })
    .expect("rasterize source banner");

    let scanned_pdf = wrap_rgb_image_as_scanned_pdf(img_w, img_h, &rgb);
    let registry = FormatRegistry::new();

    // 2. With OCR disabled: emits structured scanned warning and succeeds safely.
    let mut no_ocr = ConversionOptions::default();
    no_ocr.pdf_extract.enable_ocr_fallback = false;
    let res_no_ocr = registry
        .convert(&scanned_pdf, Some("pdf"), "md", Some("scan.pdf"), &no_ocr)
        .expect("scanned pdf without OCR still returns valid result");
    assert!(
        res_no_ocr
            .warnings
            .iter()
            .any(|w| w.contains("appears to be scanned")),
        "expected scanned warning, got: {:?}",
        res_no_ocr.warnings
    );

    // 3. With OCR enabled: runs tesseract (installed on this machine) and extracts text.
    let mut with_ocr = ConversionOptions::default();
    with_ocr.pdf_extract.enable_ocr_fallback = true;
    with_ocr.pdf_extract.ocr_languages = "spa+eng".to_string();
    let res_ocr = registry
        .convert(&scanned_pdf, Some("pdf"), "txt_raw", Some("scan.pdf"), &with_ocr)
        .expect("scanned pdf with OCR succeeds");
    assert!(
        res_ocr
            .warnings
            .iter()
            .any(|w| w.contains("appears to be scanned"))
    );
    if std::process::Command::new("tesseract")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
    {
        let text = String::from_utf8(res_ocr.bytes).expect("UTF-8");
        assert!(
            text.contains("SCANNED") || text.contains("2026"),
            "expected OCR text from tesseract, got:\n{text}\nwarnings: {:?}",
            res_ocr.warnings
        );
        assert!(
            res_ocr
                .warnings
                .iter()
                .any(|w| w.contains("extracted via tesseract OCR"))
        );
    }
}

#[test]
fn corrupted_pdf_bytes_are_rejected_without_panicking() {
    let registry = FormatRegistry::new();
    let err = registry
        .convert(
            b"%PDF-1.4\nthis is corrupted garbage",
            Some("pdf"),
            "md",
            None,
            &ConversionOptions::default(),
        )
        .unwrap_err();
    assert!(err.to_string().contains("failed to parse PDF"));
}

