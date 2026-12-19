pub mod encoding;
pub mod math;
pub mod transforms;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Canonical intermediate representation of a structured document.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Document {
    pub metadata: DocumentMetadata,
    pub blocks: Vec<Block>,
}

impl Document {
    /// Returns `true` if any block or inline node in the document contains a math expression.
    pub fn contains_math(&self) -> bool {
        blocks_contain_math(&self.blocks)
    }
}

fn blocks_contain_math(blocks: &[Block]) -> bool {
    blocks.iter().any(|block| match block {
        Block::MathDisplay(_) => true,
        Block::Heading { content, .. } | Block::Paragraph(content) => inlines_contain_math(content),
        Block::List { items, .. } => items.iter().any(|i| blocks_contain_math(&i.blocks)),
        Block::Table { headers, rows, .. } => {
            headers.iter().any(|c| inlines_contain_math(c))
                || rows
                    .iter()
                    .any(|r| r.iter().any(|c| inlines_contain_math(c)))
        }
        Block::BlockQuote(inner) => blocks_contain_math(inner),
        Block::CodeBlock { .. }
        | Block::HorizontalRule
        | Block::Image { .. }
        | Block::PageBreak => false,
    })
}

fn inlines_contain_math(inlines: &[Inline]) -> bool {
    inlines.iter().any(|inline| match inline {
        Inline::Math(_) => true,
        Inline::Strong(c)
        | Inline::Emphasis(c)
        | Inline::Strikethrough(c)
        | Inline::Link { label: c, .. } => inlines_contain_math(c),
        Inline::Text(_)
        | Inline::Code(_)
        | Inline::Image { .. }
        | Inline::SoftBreak
        | Inline::HardBreak
        | Inline::FootnoteRef(_) => false,
    })
}

/// Document-level metadata extracted from frontmatter, document properties, or ingestion.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DocumentMetadata {
    pub title: Option<String>,
    pub author: Option<String>,
    pub date: Option<String>,
    pub language: Option<String>,
    pub source_encoding: Option<String>,
    pub extra: BTreeMap<String, String>,
}

impl DocumentMetadata {
    pub fn has_frontmatter_fields(&self) -> bool {
        self.title.is_some()
            || self.author.is_some()
            || self.date.is_some()
            || self.language.is_some()
            || !self.extra.is_empty()
    }
}

/// Structural block node in the Canonical IR.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Block {
    Heading {
        level: u8,
        content: Vec<Inline>,
    },
    Paragraph(Vec<Inline>),
    List {
        ordered: bool,
        start: u64,
        items: Vec<ListItem>,
    },
    Table {
        headers: Vec<Vec<Inline>>,
        alignments: Vec<ColumnAlignment>,
        rows: Vec<Vec<Vec<Inline>>>,
    },
    CodeBlock {
        language: Option<String>,
        code: String,
    },
    /// Standalone display math equation stored in canonical LaTeX syntax.
    MathDisplay(String),
    BlockQuote(Vec<Block>),
    HorizontalRule,
    Image {
        alt: String,
        url: String,
        title: Option<String>,
    },
    PageBreak,
}

/// Single list entry, optionally carrying a GFM task checkbox state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListItem {
    pub checked: Option<bool>,
    pub blocks: Vec<Block>,
}

/// Column text alignment inside a canonical table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ColumnAlignment {
    #[default]
    Left,
    Center,
    Right,
}

/// Inline content span inside headings, paragraphs, and table cells.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Inline {
    Text(String),
    Strong(Vec<Inline>),
    Emphasis(Vec<Inline>),
    Strikethrough(Vec<Inline>),
    Code(String),
    /// Inline math expression stored in canonical LaTeX syntax.
    Math(String),
    Link {
        label: Vec<Inline>,
        url: String,
        title: Option<String>,
    },
    Image {
        alt: String,
        url: String,
        title: Option<String>,
    },
    SoftBreak,
    HardBreak,
    FootnoteRef(String),
}

/// Flattens an inline slice into plain UTF-8 text without formatting markers.
pub fn inlines_to_plain_text(inlines: &[Inline]) -> String {
    let mut out = String::new();
    append_inlines_plain(inlines, &mut out);
    out
}

fn append_inlines_plain(inlines: &[Inline], out: &mut String) {
    for inline in inlines {
        match inline {
            Inline::Text(s) | Inline::Code(s) => out.push_str(s),
            Inline::Math(tex) => out.push_str(&math::latex_to_unicode(tex)),
            Inline::Strong(children)
            | Inline::Emphasis(children)
            | Inline::Strikethrough(children) => append_inlines_plain(children, out),
            Inline::Link { label, .. } => append_inlines_plain(label, out),
            Inline::Image { alt, .. } => out.push_str(alt),
            Inline::SoftBreak => out.push(' '),
            Inline::HardBreak => out.push('\n'),
            Inline::FootnoteRef(label) => {
                out.push('[');
                out.push_str(label);
                out.push(']');
            }
        }
    }
}
