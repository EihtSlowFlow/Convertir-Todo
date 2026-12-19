use std::fmt::Write;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use typst::diag::{FileError, FileResult};
use typst::foundations::{Bytes, Datetime, Duration};
use typst::syntax::{FileId, Source};
use typst::text::{Font, FontBook};
use typst::utils::LazyHash;
use typst::{Library, LibraryExt, World};
use typst_layout::PagedDocument;
use typst_pdf::PdfOptions;

use crate::ir::math::{latex_to_typst_math, latex_to_unicode};
use crate::ir::{Block, ColumnAlignment, Document, Inline, ListItem};
use crate::pipeline::{ConversionError, ConversionOptions, DocumentWriter, TypstProfile};

const DEJAVU_SANS_REGULAR: &[u8] = include_bytes!("../../assets/fonts/DejaVuSans.ttf");
const DEJAVU_SANS_BOLD: &[u8] = include_bytes!("../../assets/fonts/DejaVuSans-Bold.ttf");
const DEJAVU_SANS_OBLIQUE: &[u8] = include_bytes!("../../assets/fonts/DejaVuSans-Oblique.ttf");
const DEJAVU_SANS_BOLD_OBLIQUE: &[u8] =
    include_bytes!("../../assets/fonts/DejaVuSans-BoldOblique.ttf");

/// Generates print-exact A4 PDFs directly from Canonical IR using embedded Typst.
/// Uses an isolated `World` with only bundled UTF-8 fonts and zero filesystem/network access.
pub struct TypstPdfWriter;

impl DocumentWriter for TypstPdfWriter {
    fn format_id(&self) -> &'static str {
        "pdf"
    }

    fn mime_type(&self) -> &'static str {
        "application/pdf"
    }

    fn file_extension(&self) -> &'static str {
        "pdf"
    }

    fn write_with_warnings(
        &self,
        doc: &Document,
        options: &ConversionOptions,
    ) -> Result<(Vec<u8>, Vec<String>), ConversionError> {
        let mut warnings = Vec::new();
        let markup = render_document_to_typst(doc, options.typst_pdf.profile, true, &mut warnings);
        match compile_typst_to_pdf(&markup, &mut warnings) {
            Ok(pdf_bytes) => Ok((pdf_bytes, warnings)),
            Err(first_err) if doc.contains_math() => {
                // Fallback safely to formatted Unicode math if an exotic LaTeX macro cannot be
                // parsed natively by Typst math mode.
                warnings.push(format!(
                    "native Typst math fallback triggered ({first_err}); rendered equations as styled Unicode"
                ));
                let safe_markup =
                    render_document_to_typst(doc, options.typst_pdf.profile, false, &mut warnings);
                let pdf_bytes = compile_typst_to_pdf(&safe_markup, &mut warnings)?;
                Ok((pdf_bytes, warnings))
            }
            Err(err) => Err(err),
        }
    }
}

struct BundledAssets {
    library: LazyHash<Library>,
    book: LazyHash<FontBook>,
    fonts: Vec<Font>,
}

fn bundled_assets() -> &'static BundledAssets {
    static ASSETS: OnceLock<BundledAssets> = OnceLock::new();
    ASSETS.get_or_init(|| {
        let mut book = FontBook::new();
        let mut fonts = Vec::new();

        let static_font_slices: [&'static [u8]; 4] = [
            DEJAVU_SANS_REGULAR,
            DEJAVU_SANS_BOLD,
            DEJAVU_SANS_OBLIQUE,
            DEJAVU_SANS_BOLD_OBLIQUE,
        ];

        for slice in static_font_slices
            .into_iter()
            .chain(typst_assets::fonts())
        {
            for font in Font::iter(Bytes::new(slice)) {
                book.push(font.info().clone());
                fonts.push(font);
            }
        }

        BundledAssets {
            library: LazyHash::new(Library::default()),
            book: LazyHash::new(book),
            fonts,
        }
    })
}

/// Strictly sandboxed Typst `World` that only exposes the generated main markup
/// and bundled in-memory UTF-8 fonts. All external file and package lookups are denied.
struct SandboxedTypstWorld {
    source: Source,
    assets: &'static BundledAssets,
}

impl SandboxedTypstWorld {
    fn new(markup: String) -> Self {
        Self {
            source: Source::detached(markup),
            assets: bundled_assets(),
        }
    }
}

impl World for SandboxedTypstWorld {
    fn library(&self) -> &LazyHash<Library> {
        &self.assets.library
    }

    fn book(&self) -> &LazyHash<FontBook> {
        &self.assets.book
    }

    fn main(&self) -> FileId {
        self.source.id()
    }

    fn source(&self, id: FileId) -> FileResult<Source> {
        if id == self.source.id() {
            Ok(self.source.clone())
        } else {
            Err(FileError::AccessDenied)
        }
    }

    fn file(&self, id: FileId) -> FileResult<Bytes> {
        if id == self.source.id() {
            Ok(Bytes::from_string(self.source.text().to_string()))
        } else {
            Err(FileError::AccessDenied)
        }
    }

    fn font(&self, index: usize) -> Option<Font> {
        self.assets.fonts.get(index).cloned()
    }

    fn today(&self, _offset: Option<Duration>) -> Option<Datetime> {
        utc_today()
    }
}

fn utc_today() -> Option<Datetime> {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    let days = (secs / 86_400) as i64;
    // Civil date conversion from Unix days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u8;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u8;
    let year = (y + i64::from(m <= 2)) as i32;
    Datetime::from_ymd(year, m, d)
}

/// Compiles already-constructed Typst markup inside the strictly sandboxed `World`.
/// Exposed for deterministic test fixture generation without filesystem/network access.
pub fn compile_sandboxed_typst_markup(
    markup: &str,
) -> Result<(Vec<u8>, Vec<String>), ConversionError> {
    let mut warnings = Vec::new();
    let pdf = compile_typst_to_pdf(markup, &mut warnings)?;
    Ok((pdf, warnings))
}

fn compile_typst_to_pdf(
    markup: &str,
    warnings: &mut Vec<String>,
) -> Result<Vec<u8>, ConversionError> {
    let world = SandboxedTypstWorld::new(markup.to_string());
    let warned = typst::compile::<PagedDocument>(&world);

    for diag in &warned.warnings {
        warnings.push(format!("typst warning: {}", diag.message));
    }

    let document = warned.output.map_err(|errors| {
        let joined = errors
            .iter()
            .map(|d| d.message.to_string())
            .collect::<Vec<_>>()
            .join("; ");
        ConversionError::Engine(format!("Typst compilation failed: {joined}"))
    })?;

    typst_pdf::pdf(&document, &PdfOptions::default()).map_err(|errors| {
        let joined = errors
            .iter()
            .map(|d| d.message.to_string())
            .collect::<Vec<_>>()
            .join("; ");
        ConversionError::Engine(format!("Typst PDF export failed: {joined}"))
    })
}

/// Escapes all Typst markup/code metacharacters so untrusted document prose
/// can never inject Typst expressions or break compilation.
pub fn escape_typst_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for ch in input.chars() {
        if matches!(
            ch,
            '\\' | '#' | '$' | '*' | '_' | '`' | '<' | '>' | '@' | '[' | ']' | '~' | '/' | '=' | '+' | '-'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn escape_typst_string_literal(input: &str) -> String {
    input
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

/// Converts a Canonical IR `Document` into complete, deterministic Typst markup.
pub fn render_document_to_typst(
    doc: &Document,
    profile: TypstProfile,
    native_math: bool,
    warnings: &mut Vec<String>,
) -> String {
    let mut out = String::with_capacity(2048);

    // Document metadata.
    let mut doc_meta_args = Vec::new();
    if let Some(title) = doc.metadata.title.as_deref().filter(|s| !s.is_empty()) {
        doc_meta_args.push(format!("title: \"{}\"", escape_typst_string_literal(title)));
    }
    if let Some(author) = doc.metadata.author.as_deref().filter(|s| !s.is_empty()) {
        doc_meta_args.push(format!(
            "author: \"{}\"",
            escape_typst_string_literal(author)
        ));
    }
    if !doc_meta_args.is_empty() {
        let _ = writeln!(out, "#set document({})", doc_meta_args.join(", "));
    }

    let running_header = doc
        .metadata
        .title
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(|t| {
            format!(
                "context if counter(page).get().first() > 1 [ #set text(size: 8.5pt, fill: luma(110)); {} #h(1fr) ]",
                escape_typst_text(t)
            )
        })
        .unwrap_or_else(|| "none".to_string());

    let lang = doc
        .metadata
        .language
        .as_deref()
        .filter(|l| l.len() == 2 && l.chars().all(|c| c.is_ascii_alphabetic()))
        .unwrap_or("es");

    // Print profile geometry, typography, widow/orphan control, and code/table styling.
    match profile {
        TypstProfile::CleanDoc => {
            let _ = writeln!(
                out,
                r#"#set page(
  paper: "a4",
  margin: (top: 2.2cm, bottom: 2.2cm, left: 2.1cm, right: 2.1cm),
  header: {running_header},
  footer: context [
    #set align(right)
    #set text(size: 8.5pt, fill: luma(110))
    #counter(page).display("1 / 1", both: true)
  ],
)
#set text(font: ("DejaVu Sans", "Libertinus Serif"), size: 10pt, lang: "{lang}", fill: luma(28))
#set par(leading: 0.68em, spacing: 1.05em, justify: false)
#set heading(numbering: none)
#show heading: set block(sticky: true, above: 1.35em, below: 0.65em)
#show heading.where(level: 1): set text(size: 17pt, weight: "bold", fill: luma(15))
#show heading.where(level: 2): set text(size: 13.5pt, weight: "bold", fill: luma(25))
#show heading.where(level: 3): set text(size: 11.5pt, weight: "bold", fill: luma(35))
"#
            );
        }
        TypstProfile::Compact => {
            let _ = writeln!(
                out,
                r#"#set page(
  paper: "a4",
  margin: (top: 1.4cm, bottom: 1.5cm, left: 1.4cm, right: 1.4cm),
  header: {running_header},
  footer: context [
    #set align(right)
    #set text(size: 8pt, fill: luma(120))
    #counter(page).display("1 / 1", both: true)
  ],
)
#set text(font: ("DejaVu Sans", "Libertinus Serif"), size: 9pt, lang: "{lang}", fill: luma(25))
#set par(leading: 0.52em, spacing: 0.72em, justify: false)
#set heading(numbering: none)
#show heading: set block(sticky: true, above: 1.0em, below: 0.45em)
#show heading.where(level: 1): set text(size: 14pt, weight: "bold")
#show heading.where(level: 2): set text(size: 11.5pt, weight: "bold")
#show heading.where(level: 3): set text(size: 10pt, weight: "bold")
"#
            );
        }
        TypstProfile::Academic => {
            let _ = writeln!(
                out,
                r#"#set page(
  paper: "a4",
  margin: (top: 2.5cm, bottom: 2.5cm, left: 2.5cm, right: 2.5cm),
  header: {running_header},
  footer: context [
    #set align(center)
    #set text(size: 9pt, fill: luma(90))
    #counter(page).display("1 / 1", both: true)
  ],
)
#set text(font: ("Libertinus Serif", "DejaVu Sans"), size: 11pt, lang: "{lang}", fill: luma(20))
#set par(leading: 0.76em, spacing: 1.1em, justify: true)
#set heading(numbering: "1.1")
#show heading: set block(sticky: true, above: 1.4em, below: 0.7em)
"#
            );
        }
    }

    // Shared monospace code block wrapping, inline code, and table defaults.
    out.push_str(
        r##"#show raw: set text(font: "DejaVu Sans Mono", size: 8.6pt)
#show raw.where(block: true): it => block(
  width: 100%,
  fill: luma(246),
  stroke: 0.5pt + luma(210),
  inset: 8pt,
  radius: 3pt,
  breakable: true,
  it,
)
#show raw.where(block: false): box.with(
  fill: luma(242),
  inset: (x: 3pt, y: 0pt),
  outset: (y: 2pt),
  radius: 2pt,
)
#set table(
  stroke: 0.5pt + luma(195),
  inset: (x: 6pt, y: 5pt),
  fill: (_, y) => if y == 0 { luma(240) } else { none },
)
#show link: set text(fill: rgb("#1d4ed8"))

"##,
    );

    // Optional metadata header banner if title exists and document does not start with an H1.
    let starts_with_h1 = matches!(doc.blocks.first(), Some(Block::Heading { level: 1, .. }));
    if !starts_with_h1
        && let Some(title) = doc.metadata.title.as_deref().filter(|s| !s.is_empty())
    {
        let _ = writeln!(out, "= {}\n", escape_typst_text(title));
    }

    render_blocks(&doc.blocks, native_math, &mut out, warnings);
    out
}

fn render_blocks(
    blocks: &[Block],
    native_math: bool,
    out: &mut String,
    warnings: &mut Vec<String>,
) {
    for block in blocks {
        render_block(block, native_math, out, warnings);
        out.push_str("\n\n");
    }
}

fn render_block(block: &Block, native_math: bool, out: &mut String, warnings: &mut Vec<String>) {
    match block {
        Block::Heading { level, content } => {
            let eqs = "=".repeat(usize::from((*level).clamp(1, 6)));
            let _ = write!(out, "{eqs} ");
            render_inlines(content, native_math, out, warnings);
        }
        Block::Paragraph(inlines) => {
            render_inlines(inlines, native_math, out, warnings);
        }
        Block::List {
            ordered,
            start,
            items,
        } => {
            render_list(*ordered, *start, items, native_math, out, warnings);
        }
        Block::Table {
            headers,
            alignments,
            rows,
        } => {
            render_table(headers, alignments, rows, native_math, out, warnings);
        }
        Block::CodeBlock { language, code } => {
            let lang = sanitize_code_lang(language.as_deref().unwrap_or(""));
            out.push_str(&format_typst_raw_block(code, &lang));
        }
        Block::MathDisplay(tex) => {
            if native_math {
                let typst_expr = latex_to_typst_math(tex);
                let _ = write!(out, "$ {typst_expr} $");
            } else {
                let uni = latex_to_unicode(tex);
                let _ = write!(
                    out,
                    "#align(center)[#emph[{}]]",
                    escape_typst_text(&uni)
                );
            }
        }
        Block::BlockQuote(inner) => {
            out.push_str(
                "#block(width: 100%, inset: (left: 10pt, y: 4pt), stroke: (left: 2.5pt + luma(160)), fill: luma(250), breakable: true)[\n",
            );
            render_blocks(inner, native_math, out, warnings);
            out.push(']');
        }
        Block::HorizontalRule => {
            out.push_str("#line(length: 100%, stroke: 0.6pt + luma(185))");
        }
        Block::Image { alt, url, .. } => {
            warnings.push(format!(
                "external or local image '{url}' rendered as sandboxed placeholder in Typst PDF"
            ));
            let label = if alt.trim().is_empty() {
                url.as_str()
            } else {
                alt.as_str()
            };
            let _ = write!(
                out,
                "#block(width: 100%, stroke: 0.5pt + luma(185), inset: 8pt, radius: 3pt, fill: luma(248))[*\\[Imagen: {}]*]",
                escape_typst_text(label)
            );
        }
        Block::PageBreak => {
            out.push_str("#pagebreak()");
        }
    }
}

fn render_list(
    ordered: bool,
    start: u64,
    items: &[ListItem],
    native_math: bool,
    out: &mut String,
    warnings: &mut Vec<String>,
) {
    if ordered {
        let _ = writeln!(out, "#enum(start: {},", start.max(1));
    } else {
        out.push_str("#list(\n");
    }

    for item in items {
        out.push_str("  [");
        if let Some(checked) = item.checked {
            out.push_str(if checked { "☑ " } else { "☐ " });
        }
        for (idx, block) in item.blocks.iter().enumerate() {
            if idx > 0 {
                out.push_str("\n\n");
            }
            render_block(block, native_math, out, warnings);
        }
        out.push_str("],\n");
    }

    out.push(')');
}

fn render_table(
    headers: &[Vec<Inline>],
    alignments: &[ColumnAlignment],
    rows: &[Vec<Vec<Inline>>],
    native_math: bool,
    out: &mut String,
    warnings: &mut Vec<String>,
) {
    let col_count = headers
        .len()
        .max(rows.iter().map(Vec::len).max().unwrap_or(0));
    if col_count == 0 {
        return;
    }

    let cols_spec = vec!["1fr"; col_count].join(", ");
    let align_spec: String = (0..col_count)
        .map(|c| match alignments.get(c).copied().unwrap_or(ColumnAlignment::Left) {
            ColumnAlignment::Left => "left",
            ColumnAlignment::Center => "center",
            ColumnAlignment::Right => "right",
        })
        .collect::<Vec<_>>()
        .join(", ");

    let _ = writeln!(
        out,
        "#table(\n  columns: ({cols_spec}),\n  align: ({align_spec}),"
    );

    if !headers.is_empty() {
        out.push_str("  table.header(\n");
        for c in 0..col_count {
            out.push_str("    [*");
            if let Some(cell) = headers.get(c) {
                render_inlines(cell, native_math, out, warnings);
            }
            out.push_str("*],\n");
        }
        out.push_str("  ),\n");
    }

    for row in rows {
        for c in 0..col_count {
            out.push_str("  [");
            if let Some(cell) = row.get(c) {
                render_inlines(cell, native_math, out, warnings);
            }
            out.push_str("],\n");
        }
    }

    out.push(')');
}

fn render_inlines(
    inlines: &[Inline],
    native_math: bool,
    out: &mut String,
    warnings: &mut Vec<String>,
) {
    for inline in inlines {
        match inline {
            Inline::Text(text) => out.push_str(&escape_typst_text(text)),
            Inline::Strong(children) => {
                out.push_str("#strong[");
                render_inlines(children, native_math, out, warnings);
                out.push(']');
            }
            Inline::Emphasis(children) => {
                out.push_str("#emph[");
                render_inlines(children, native_math, out, warnings);
                out.push(']');
            }
            Inline::Strikethrough(children) => {
                out.push_str("#strike[");
                render_inlines(children, native_math, out, warnings);
                out.push(']');
            }
            Inline::Code(code) => {
                let _ = write!(
                    out,
                    "#raw(\"{}\")",
                    escape_typst_string_literal(code)
                );
            }
            Inline::Math(tex) => {
                if native_math {
                    let typst_expr = latex_to_typst_math(tex);
                    let _ = write!(out, "${typst_expr}$");
                } else {
                    let uni = latex_to_unicode(tex);
                    let _ = write!(out, "#emph[{}]", escape_typst_text(&uni));
                }
            }
            Inline::Link { label, url, .. } => {
                let is_safe_scheme = url.starts_with("http://")
                    || url.starts_with("https://")
                    || url.starts_with("mailto:");
                if is_safe_scheme {
                    let _ = write!(out, "#link(\"{}\")[", escape_typst_string_literal(url));
                    render_inlines(label, native_math, out, warnings);
                    out.push(']');
                } else {
                    render_inlines(label, native_math, out, warnings);
                }
            }
            Inline::Image { alt, url, .. } => {
                warnings.push(format!(
                    "inline image '{url}' rendered as text placeholder in Typst PDF"
                ));
                let label = if alt.trim().is_empty() {
                    url.as_str()
                } else {
                    alt.as_str()
                };
                let _ = write!(out, "\\[Imagen: {}]", escape_typst_text(label));
            }
            Inline::SoftBreak => out.push(' '),
            Inline::HardBreak => out.push_str(" \\\n"),
            Inline::FootnoteRef(label) => {
                let _ = write!(out, "#super[\\[{}]]", escape_typst_text(label));
            }
        }
    }
}

fn sanitize_code_lang(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '+' | '#'))
        .take(24)
        .collect()
}

fn format_typst_raw_block(code: &str, lang: &str) -> String {
    let mut best = 0usize;
    let mut cur = 0usize;
    for ch in code.chars() {
        if ch == '`' {
            cur += 1;
            best = best.max(cur);
        } else {
            cur = 0;
        }
    }
    let fence = "`".repeat((best + 1).max(3));
    let body = code.trim_end_matches('\n');
    format!("{fence}{lang}\n{body}\n{fence}")
}

