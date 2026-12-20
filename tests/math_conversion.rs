use std::io::{Cursor, Read};

use text_converter::bridges::external_tool_status;
use text_converter::pipeline::{ConversionOptions, FormatRegistry};
use zip::ZipArchive;

fn read_docx_document_xml(docx_bytes: &[u8]) -> String {
    let mut archive = ZipArchive::new(Cursor::new(docx_bytes)).expect("valid docx zip");
    let mut entry = archive
        .by_name("word/document.xml")
        .expect("word/document.xml present");
    let mut xml = String::new();
    entry.read_to_string(&mut xml).expect("utf8 xml");
    xml
}

#[test]
fn transformer_power_formula_converts_to_native_omml_in_docx_across_input_styles() {
    let registry = FormatRegistry::new();
    let opts = ConversionOptions::default();

    let inputs = [
        // 1. Tight $$ display block (no surrounding blank lines)
        "sobre la potencia:\n$$\nW_t = V \\times I \\qquad W_p = W_s \\qquad V_p \\times I_p = V_s \\times I_s\n$$\nDe esta igualdad se desprende que las corrientes guardan una relación inversa respecto a las tensiones y espiras:\n",
        // 2. LaTeX \[ ... \] delimiters
        "sobre la potencia:\n\\[\nW_t = V \\times I \\qquad W_p = W_s \\qquad V_p \\times I_p = V_s \\times I_s\n\\]\nDe esta igualdad se desprende que las corrientes guardan una relación inversa respecto a las tensiones y espiras:\n",
        // 3. Fenced ```math block
        "sobre la potencia:\n```math\nW_t = V \\times I \\qquad W_p = W_s \\qquad V_p \\times I_p = V_s \\times I_s\n```\nDe esta igualdad se desprende que las corrientes guardan una relación inversa respecto a las tensiones y espiras:\n",
        // 4. Bare copy-pasted LaTeX line without delimiters
        "sobre la potencia:\nW_t = V \\times I \\qquad W_p = W_s \\qquad V_p \\times I_p = V_s \\times I_s\nDe esta igualdad se desprende que las corrientes guardan una relación inversa respecto a las tensiones y espiras:\n",
    ];

    for (idx, md) in inputs.iter().enumerate() {
        let docx_res = registry
            .convert(md.as_bytes(), Some("md"), "docx", Some("potencia.md"), &opts)
            .expect("md -> docx succeeds");
        let xml = read_docx_document_xml(&docx_res.bytes);

        // Must never dump raw LaTeX tokens into the DOCX text.
        assert!(
            !xml.contains(r"\times") && !xml.contains(r"\qquad"),
            "case {idx} leaked raw LaTeX into DOCX XML:\n{xml}"
        );

        if external_tool_status().pandoc {
            // Native OOXML OMML equations understood by Google Docs, Word, and LibreOffice.
            assert!(
                xml.contains("<m:oMathPara>") && xml.contains("<m:oMath>") && xml.contains("<m:sSub>"),
                "case {idx} missing native OMML tags in DOCX XML:\n{xml}"
            );
            assert!(xml.contains('×'), "case {idx} missing multiplication sign in OMML");

            // Round-trip DOCX -> MD preserves equations cleanly.
            let back = registry
                .convert(&docx_res.bytes, Some("docx"), "md", None, &opts)
                .expect("docx -> md round-trip");
            let back_md = String::from_utf8(back.bytes).expect("UTF-8");
            assert!(
                back_md.contains("sobre la potencia:") && back_md.contains(r"\times"),
                "case {idx} round-trip lost text/math:\n{back_md}"
            );
        }
    }
}

#[test]
fn math_renders_cleanly_across_pdf_html_txt_docs_txt_raw_and_markdown() {
    let registry = FormatRegistry::new();
    let opts = ConversionOptions::default();

    let md = r#"# Relación de Transformación

sobre la potencia:
$$
W_t = V \times I \qquad W_p = W_s \qquad V_p \times I_p = V_s \times I_s
$$
De esta igualdad se desprende que $\frac{I_p}{I_s} = \frac{V_s}{V_p} = \frac{N_s}{N_p}$ y la impedancia $Z = \sqrt{R^2 + X^2}\ \Omega$.

Código literal que no debe tocarse: `W_t = V \times I`.
"#;

    // 1. TXT docs: crisp Unicode subscripts & symbols, code span preserved literally.
    let txt_docs = String::from_utf8(
        registry
            .convert(md.as_bytes(), Some("md"), "txt_docs", None, &opts)
            .expect("md -> txt_docs")
            .bytes,
    )
    .expect("UTF-8");
    assert!(txt_docs.contains("Wₜ = V × I    Wₚ = Wₛ    Vₚ × Iₚ = Vₛ × Iₛ"));
    assert!(txt_docs.contains("Iₚ/Iₛ = Vₛ/Vₚ = Nₛ/Nₚ"));
    let txt_docs_unwrapped = txt_docs.replace('\n', " ");
    assert!(
        txt_docs_unwrapped.contains("√(R² + X²)"),
        "expected unicode root in:\n{txt_docs}"
    );
    assert!(txt_docs.contains('Ω'));
    assert!(txt_docs.contains(r"`W_t = V \times I`"));

    // 2. TXT raw: clean Unicode math with zero raw `\qquad`.
    let txt_raw = String::from_utf8(
        registry
            .convert(md.as_bytes(), Some("md"), "txt_raw", None, &opts)
            .expect("md -> txt_raw")
            .bytes,
    )
    .expect("UTF-8");
    assert!(txt_raw.contains("Wₜ = V × I"));
    assert!(!txt_raw.contains(r"\qquad"));

    // 3. HTML: semantic math classes, <sub>, fractions, zero raw LaTeX.
    let html = String::from_utf8(
        registry
            .convert(md.as_bytes(), Some("md"), "html", None, &opts)
            .expect("md -> html")
            .bytes,
    )
    .expect("UTF-8");
    assert!(html.contains("<div class=\"math-display\">"));
    assert!(html.contains("<sub>t</sub>"));
    assert!(html.contains("<span class=\"math-frac\">"));
    assert!(html.contains("×"));
    assert!(!html.contains(r"\qquad"));

    // 4. Typst PDF: compiles natively with typeset math and zero raw LaTeX leakage.
    let pdf_res = registry
        .convert(md.as_bytes(), Some("md"), "pdf", None, &opts)
        .expect("md -> pdf");
    assert!(pdf_res.bytes.starts_with(b"%PDF-"));

    // 5. Markdown round-trip preserves $$...$$ and $...$ intact.
    let md_out = String::from_utf8(
        registry
            .convert(md.as_bytes(), Some("md"), "md", None, &opts)
            .expect("md -> md")
            .bytes,
    )
    .expect("UTF-8");
    assert!(md_out.contains("$$\nW_t = V \\times I \\qquad W_p = W_s \\qquad V_p \\times I_p = V_s \\times I_s\n$$"));
    assert!(md_out.contains(r"$\frac{I_p}{I_s} = \frac{V_s}{V_p} = \frac{N_s}{N_p}$"));
}

#[test]
fn inline_bare_latex_units_decimal_commas_and_docx_tables_convert_cleanly() {
    let registry = FormatRegistry::new();
    let opts = ConversionOptions::default();

    // Exact patterns reported from user's screenshot (bare `\text{...}` and `{,}` without `$`,
    // plus spaced `$ 10\text{ A} $` and a table).
    let input = r#"| Caso | Vp | Ip | Vs | Is | Potencia |
| :--- | ---: | ---: | ---: | ---: | ---: |
| Ejemplo esquemático | 1.000\text{ V} | 2\text{ A} | 200\text{ V} | 10\text{ A} | 2.000\text{ W} |
| Trafo de comando 50\text{ W} | 220\text{ V} | 0{,}23\text{ A} | 24\text{ V} | 2{,}08\text{ A} | 50\text{ W} |
| Esquema elevador | 220\text{ VCA} | $ 2\text{ A} $ | 440\text{ VCA} | 1\text{ A} | 440\text{ W} |

El último caso explica por qué las líneas operan en alta tensión (como 220.000\text{ V} o 23.000\text{ V}).
"#;

    // 1. Direct MD -> txt_docs: aligned table preserved, zero raw `\text{` or `{,}`.
    let txt_docs = String::from_utf8(
        registry
            .convert(input.as_bytes(), Some("md"), "txt_docs", None, &opts)
            .expect("md -> txt_docs")
            .bytes,
    )
    .expect("UTF-8");
    assert!(!txt_docs.contains(r"\text{"), "raw \\text leaked in:\n{txt_docs}");
    assert!(!txt_docs.contains("{,}"), "raw {{,}} leaked in:\n{txt_docs}");
    assert!(txt_docs.contains("+==="), "table border missing in:\n{txt_docs}");
    assert!(txt_docs.contains("0,23 A"));
    assert!(txt_docs.contains("2,08 A"));
    assert!(txt_docs.contains("220 VCA"));
    assert!(txt_docs.contains("2.000 W"));
    assert!(txt_docs.replace('\n', " ").contains("220.000 V o 23.000 V"));

    // 2. Plain TXT input -> txt_docs also cleans bare LaTeX units automatically via IR normalization.
    let raw_txt = "Trafo 50\\text{ W}: 220\\text{ V}, 0{,}23\\text{ A}, 24\\text{ V}, 2{,}08\\text{ A} (220.000\\text{ V}).\n";
    let from_txt = String::from_utf8(
        registry
            .convert(raw_txt.as_bytes(), Some("txt_raw"), "txt_docs", None, &opts)
            .expect("txt_raw -> txt_docs")
            .bytes,
    )
    .expect("UTF-8");
    assert_eq!(
        from_txt.replace('\n', " ").trim(),
        "Trafo 50 W: 220 V, 0,23 A, 24 V, 2,08 A (220.000 V)."
    );

    // 3. MD -> DOCX -> txt_docs round-trip keeps the table intact AND zero raw `\text{` or `{,}`.
    let docx = registry
        .convert(input.as_bytes(), Some("md"), "docx", None, &opts)
        .expect("md -> docx");
    let docx_xml = read_docx_document_xml(&docx.bytes);
    assert!(!docx_xml.contains(r"\text{"), "raw \\text leaked in DOCX");
    assert!(!docx_xml.contains("{,}"), "raw {{,}} leaked in DOCX");

    let docx_to_txt = String::from_utf8(
        registry
            .convert(&docx.bytes, Some("docx"), "txt_docs", None, &opts)
            .expect("docx -> txt_docs")
            .bytes,
    )
    .expect("UTF-8");
    assert!(
        docx_to_txt.contains("+==="),
        "table was flattened on docx -> txt_docs:\n{docx_to_txt}"
    );
    assert!(!docx_to_txt.contains(r"\text{"));
    assert!(!docx_to_txt.contains("{,}"));
    assert!(docx_to_txt.contains("220 VCA"));

    // 4. MD -> Typst PDF compiles cleanly with Spanish decimal `{,}` (no `(,)` artifact).
    let pdf = registry
        .convert(input.as_bytes(), Some("md"), "pdf", None, &opts)
        .expect("md -> pdf");
    assert!(pdf.bytes.starts_with(b"%PDF-"));
}

#[test]
fn bare_inline_subscripts_convert_consistently_without_breaking_snake_case() {
    let registry = FormatRegistry::new();
    let opts = ConversionOptions::default();

    let md = concat!(
        "En un transformador ideal, la potencia en el primario (W_p o P_1) es idéntica al secundario (W_s o P_2).\n\n",
        "Encabezados: Tensión primario (V_p), Corriente primario (I_p), Tensión secundario (V_s), ",
        "Corriente secundario (I_s), Potencia (W_t), resistencia R_{eq} y factor 10^3.\n\n",
        "Identificadores que NO deben alterarse: txt_docs, e_mail, a_b_c, v_max y `W_p`.\n\n",
        "<table><thead><tr><th>Caso</th><th>Tensión (V_p)</th></tr></thead>",
        "<tbody><tr><td>Trafo</td><td>220\\text{ V}</td></tr></tbody></table>\n",
    );

    let txt_docs = String::from_utf8(
        registry
            .convert(md.as_bytes(), Some("md"), "txt_docs", None, &opts)
            .expect("md -> txt_docs")
            .bytes,
    )
    .expect("UTF-8");

    let flat = txt_docs.replace('\n', " ");
    assert!(flat.contains("(Wₚ o P₁)"), "missing (Wₚ o P₁) in:\n{txt_docs}");
    assert!(flat.contains("(Wₛ o P₂)"), "missing (Wₛ o P₂) in:\n{txt_docs}");
    assert!(flat.contains("(Vₚ)"), "missing (Vₚ) in:\n{txt_docs}");
    assert!(flat.contains("(Iₚ)"), "missing (Iₚ) in:\n{txt_docs}");
    assert!(flat.contains("(Vₛ)"), "missing (Vₛ) in:\n{txt_docs}");
    assert!(flat.contains("(Iₛ)"), "missing (Iₛ) in:\n{txt_docs}");
    assert!(flat.contains("(Wₜ)"), "missing (Wₜ) in:\n{txt_docs}");
    assert!(flat.contains("10³"), "missing 10³ in:\n{txt_docs}");

    // snake_case identifiers and backtick code spans stay 100% literal.
    assert!(flat.contains("txt_docs"));
    assert!(flat.contains("e_mail"));
    assert!(flat.contains("a_b_c"));
    assert!(flat.contains("v_max"));
    assert!(flat.contains("`W_p`"));

    // Embedded HTML table parsed into canonical Block::Table with cleaned units & subscripts.
    assert!(txt_docs.contains("+==="), "embedded HTML table lost in:\n{txt_docs}");
    assert!(txt_docs.contains("220 V"));

    // Also verify DOCX output generates OMML `<m:sSub>` for `(W_p o P_1)`!
    let docx = registry
        .convert(md.as_bytes(), Some("md"), "docx", None, &opts)
        .expect("md -> docx");
    let xml = read_docx_document_xml(&docx.bytes);
    if external_tool_status().pandoc {
        assert!(xml.contains("<m:sSub>"), "missing OMML subscripts in DOCX");
        // Prose `(W_p o P_1)` became OMML `<m:sSub>`, while backtick code `` `W_p` `` stayed verbatim.
        assert!(!xml.contains("W_p o P_1"), "raw W_p o P_1 leaked into DOCX");
        assert!(!xml.contains("P_1"), "raw P_1 leaked into DOCX");
        assert!(!xml.contains("V_p"), "raw V_p leaked into DOCX");
    }
}

#[test]
fn braced_subscripts_r_carga_and_tsv_tables_convert_to_omml_and_bordered_docx_tables() {
    let registry = FormatRegistry::new();
    let opts = ConversionOptions::default();

    // Exact bullet from user's screenshot 1 + exact 7-column table as TSV (tab-separated).
    let md = concat!(
        "- Reflejo de carga: Al conectar una resistencia de carga (R_{carga}) y alternativa (R_{\\text{carga}}) ",
        "en el secundario, circula corriente (I_s) y aumenta la del primario (I_p), reflejando impedancia (Z_r).\n\n",
        "Caso analizado\tTensión primario (V_p)\tCorriente primario (I_p)\tTensión secundario (V_s)\tCorriente secundario (I_s)\tPotencia (W_t)\tRelación de espiras / efecto\n",
        "Ejemplo esquemático (PDF y Meet)\t1.000\\text{ V}\t2\\text{ A}\t200\\text{ V}\t10\\text{ A}\t2.000\\text{ W}\t50 vueltas a 10 vueltas (reductor 5:1)\n",
        "Trafo de comando 50\\text{ W} (YouTube)\t220\\text{ V}\t0{,}23\\text{ A}\t24\\text{ V}\t2{,}08\\text{ A}\t50\\text{ W}\tBaja tensión sube corriente (I = W / V)\n",
    );

    // 1. Markdown output must wrap R_{carga} and R_{\text{carga}} cleanly in $...$ and emit GFM table.
    let md_out = String::from_utf8(
        registry
            .convert(md.as_bytes(), Some("md"), "md", None, &opts)
            .expect("md -> md")
            .bytes,
    )
    .expect("UTF-8");
    assert!(md_out.contains("($R_{carga}$)"), "expected ($R_{{carga}}$) in:\n{md_out}");
    assert!(
        md_out.contains("($R_{\\text{carga}}$)"),
        "expected ($R_{{\\text{{carga}}}}$) in:\n{md_out}"
    );
    assert!(md_out.contains("| Caso analizado |"), "TSV table not converted to GFM pipe table:\n{md_out}");

    // 2. TXT docs must render aligned ASCII table (+===+) and zero raw `{carga}` or `\text{`.
    let txt_docs = String::from_utf8(
        registry
            .convert(md.as_bytes(), Some("md"), "txt_docs", None, &opts)
            .expect("md -> txt_docs")
            .bytes,
    )
    .expect("UTF-8");
    assert!(txt_docs.contains("+==="), "TSV table lost in txt_docs:\n{txt_docs}");
    assert!(!txt_docs.contains("{carga}"), "raw {{carga}} leaked in:\n{txt_docs}");
    assert!(!txt_docs.contains(r"\text{"));
    assert!(txt_docs.contains("0,23 A"));

    // 3. DOCX must emit OMML `<m:sSub>` for `R_{carga}` AND real `<w:tbl>` with `<w:tblBorders>`.
    let docx = registry
        .convert(md.as_bytes(), Some("md"), "docx", None, &opts)
        .expect("md -> docx");
    let xml = read_docx_document_xml(&docx.bytes);
    assert!(xml.contains("<w:tbl>"), "table missing in DOCX XML");
    assert!(xml.contains("<w:tblBorders>"), "table borders missing in DOCX XML");
    assert!(!xml.contains("R_{carga}"), "raw R_{{carga}} leaked into DOCX XML:\n{xml}");
    assert!(!xml.contains("{carga}"), "raw {{carga}} leaked into DOCX XML:\n{xml}");
    if external_tool_status().pandoc {
        assert!(xml.contains("<m:sSub>"), "missing OMML subscript for R_carga");
    }
}

#[test]
fn resistivity_table_degrees_exponents_and_pandoc_table_styling_render_cleanly() {
    let registry = FormatRegistry::new();
    let opts = ConversionOptions::default();

    // 1. Exact resistivity table from user screenshot (bare LaTeX units, degrees, Spanish decimals).
    let table_only = concat!(
        "| Material | Resistividad \\rho (\\Omega \\cdot \\text{mm}^2 / \\text{m}) a 20^\\circ\\text{C} | Comportamiento comparativo destacado en el curso |\n",
        "|---|---|---|\n",
        "| **Plata** | 0{,}015 | El mejor conductor de la tabla, pero inviable en obra por su altísimo costo económico. |\n",
        "| **Cobre** | 0{,}017 | Estándar en instalaciones domiciliarias (en el Manual figura 0{,}0178). |\n",
        "| **Oro** | 0{,}021 | Más resistivo que el cobre y la plata a 20^\\circ\\text{C}, pero superior cuando trabaja a altas temperaturas. |\n",
    );

    let docx_native = registry
        .convert(table_only.as_bytes(), Some("md"), "docx", None, &opts)
        .expect("resistivity table -> native docx");
    let xml_native = read_docx_document_xml(&docx_native.bytes);
    assert!(!xml_native.contains(r"\circ"), "raw \\circ leaked:\n{xml_native}");
    assert!(!xml_native.contains("^2"), "raw ^2 leaked:\n{xml_native}");
    assert!(!xml_native.contains("{,}"), "raw {{,}} leaked:\n{xml_native}");
    assert!(xml_native.contains("20°C"), "missing clean 20°C in DOCX");
    assert!(xml_native.contains("mm²"), "missing clean mm² in DOCX");
    assert!(xml_native.contains("0,015"), "missing clean 0,015 in DOCX");
    assert!(xml_native.contains("0,0178"), "missing clean 0,0178 in DOCX");
    assert!(xml_native.contains("EEF2F6"), "missing shaded header row");
    assert!(xml_native.contains("F8FAFC"), "missing zebra row");
    assert!(xml_native.contains("<w:tcBorders>"), "missing cell borders");

    // 2. Same table combined with a real algebraic equation (forces Pandoc OMML path) —
    //    both the equation AND the unified styled table (borders, shading, zebra, bold header,
    //    proportional column widths) must render cleanly.
    let with_formula = format!("La resistencia depende del material:\n$$\nR = \\rho \\cdot \\frac{{L}}{{S}}\n$$\n\n{table_only}");
    let docx_pandoc = registry
        .convert(with_formula.as_bytes(), Some("md"), "docx", None, &opts)
        .expect("formula + resistivity table -> pandoc docx");
    let xml_pandoc = read_docx_document_xml(&docx_pandoc.bytes);
    assert!(!xml_pandoc.contains(r"\circ"), "raw \\circ leaked in pandoc DOCX");
    assert!(!xml_pandoc.contains("^2"), "raw ^2 leaked in pandoc DOCX");
    assert!(xml_pandoc.contains("20°C"), "missing clean 20°C in pandoc DOCX");
    assert!(xml_pandoc.contains("mm²"), "missing clean mm² in pandoc DOCX");
    assert!(xml_pandoc.contains("0,015"), "missing clean 0,015 in pandoc DOCX");
    assert!(xml_pandoc.contains("EEF2F6"), "missing shaded header in pandoc DOCX");
    assert!(xml_pandoc.contains("F8FAFC"), "missing zebra row in pandoc DOCX");
    assert!(xml_pandoc.contains("<w:tcBorders>"), "missing cell borders in pandoc DOCX");
    assert!(xml_pandoc.contains("<w:cantSplit"), "missing cantSplit in pandoc DOCX");
    assert!(!xml_pandoc.contains(r#"w:val="Table""#), "Pandoc raw Table style should be replaced");
    if external_tool_status().pandoc {
        assert!(xml_pandoc.contains("<m:oMathPara>"), "missing display OMML equation");
        assert!(xml_pandoc.contains("<m:f>"), "missing OMML fraction for L/S");
    }
}

#[test]
fn ordered_list_items_with_inline_latex_never_trigger_display_math_block() {
    let registry = FormatRegistry::new();
    let opts = ConversionOptions::default();

    // Exact numbered list structure from user screenshot that previously triggered
    // `is_bare_latex_math_line` and wrapped prose items in broken `$$ ... $$` blocks.
    let md = concat!(
        "## Lectura del apunte escrito frente al cálculo completo de ida y vuelta\n\n",
        "1. **Cálculo considerando L = 45\\text{ m} totales (apunte PDF y ejercicios del Meet):** ",
        "Si los 45\\text{ m} representan la suma total de ambos tramos (22{,}5\\text{ m} de fase más ",
        "22{,}5\\text{ m} de neutro), la resistencia para 0{,}5\\text{ mm}^2 resulta: ",
        "R = \\frac{0{,}017 \\times 45}{0{,}5} = 1{,}53\\ \\Omega. Al multiplicar por los 25\\text{ A} ",
        "de consumo, la caída de tensión es \\Delta V = 25\\text{ A} \\times 1{,}53\\ \\Omega = ",
        "38{,}25\\text{ V}, por lo que al departamento llegan apenas 220\\text{ V} - 38{,}25\\text{ V} = 181{,}75\\text{ V}.\n",
        "2. **Cálculo considerando 45\\text{ m} de distancia lineal (ida y vuelta = 90\\text{ m}, clase de YouTube):** ",
        "La resistencia se duplica a 3{,}06\\ \\Omega y la caída sube a \\Delta V = 25\\text{ A} \\times 3{,}06\\ \\Omega = 76{,}5\\text{ V}.\n",
    );

    let docx = registry
        .convert(md.as_bytes(), Some("md"), "docx", None, &opts)
        .expect("ordered list with inline latex -> docx");
    let xml = read_docx_document_xml(&docx.bytes);

    assert!(!xml.contains("$$"), "literal $$ leaked into DOCX XML:\n{xml}");
    assert!(!xml.contains("<m:oMathPara>"), "prose list item wrongly wrapped as display math");
    assert!(xml.contains("Cálculo considerando"), "list item prose mangled or glued");
    assert!(xml.contains("de distancia lineal"), "item 2 prose collapsed into math");
    assert!(xml.contains("0,5 mm²"), "expected clean 0,5 mm²");
    assert!(xml.contains("181,75 V"), "expected clean 181,75 V");
    if external_tool_status().pandoc {
        assert!(xml.contains("<m:f>"), "expected native OMML fraction for R = 0,017*45/0,5");
    }
}

#[test]
fn bold_percentage_and_unescaped_percent_in_math_never_leak_into_docx() {
    let registry = FormatRegistry::new();
    let opts = ConversionOptions::default();

    // Exact sentence from user screenshot where `pulldown-cmark` unescaped `\%` -> `%`
    // inside bare `\mathbf{2{,}3\%}`, previously breaking Pandoc's math parser.
    let md = concat!(
        "Expresado en porcentaje respecto de 220\\text{ V}, resulta ",
        "\\Delta U\\% = \\frac{5{,}03}{220} = \\mathbf{2{,}3\\%}, ",
        "cumpliendo el límite máximo exigido del 3\\%.\n\n",
        "También dentro de ecuación completa: $\\Delta U\\% = \\frac{5{,}03}{220} = \\mathbf{2{,}3\\%}$.\n",
    );

    let docx = registry
        .convert(md.as_bytes(), Some("md"), "docx", None, &opts)
        .expect("mathbf percent -> docx");
    let xml = read_docx_document_xml(&docx.bytes);

    assert!(!xml.contains(r"\mathbf"), "raw \\mathbf leaked into DOCX:\n{xml}");
    assert!(!xml.contains("$"), "raw $ delimiter leaked into DOCX:\n{xml}");
    assert!(!xml.contains("{,}"), "raw {{,}} leaked into DOCX:\n{xml}");
    assert!(xml.contains("2,3%"), "expected bold 2,3% in DOCX");
    assert!(xml.contains("<w:b"), "expected bold formatting for \\mathbf{{2{{,}}3\\%}}");
    if external_tool_status().pandoc {
        assert!(xml.contains("<m:f>"), "expected native OMML fraction for 5,03/220");
    }
}

