use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::io::Write as _;

use flate2::Compression;
use flate2::write::ZlibEncoder;
use lopdf::{Dictionary, Object, ObjectId, Stream, dictionary};
use ttf_parser::Face;

use crate::pipeline::ConversionError;

const DEJAVU_SANS_TTF: &[u8] = include_bytes!("../../assets/fonts/DejaVuSans.ttf");

/// Resource name attached to pages/appearance streams for our embedded UTF-8 TrueType font.
pub const EMBEDDED_FONT_RESOURCE_NAME: &str = "F_TC_UTF8";

/// Tracks glyphs used across stamped UTF-8 overlays/appearances so we emit exact
/// `/W` advance widths and `/ToUnicode` CMap entries in a Type0 / CIDFontType2 font.
pub struct EmbeddedUtf8FontBuilder {
    face: Face<'static>,
    used_glyphs: BTreeMap<u16, char>,
}

impl EmbeddedUtf8FontBuilder {
    pub fn new() -> Result<Self, ConversionError> {
        let face = Face::parse(DEJAVU_SANS_TTF, 0).map_err(|err| {
            ConversionError::Engine(format!("failed parsing bundled DejaVuSans.ttf: {err}"))
        })?;
        Ok(Self {
            face,
            used_glyphs: BTreeMap::new(),
        })
    }

    /// Maps a UTF-8 string into Identity-H 16-bit big-endian glyph IDs and records every glyph
    /// so `/W` widths and `/ToUnicode` stay 100% accurate for Spanish/Unicode characters.
    pub fn encode_text_to_gid_bytes(&mut self, text: &str) -> Vec<u8> {
        let mut out = Vec::with_capacity(text.len() * 2);
        let fallback_gid = self.face.glyph_index('?').map(|g| g.0).unwrap_or(0);

        for ch in text.chars() {
            let gid = self
                .face
                .glyph_index(ch)
                .map(|g| g.0)
                .unwrap_or(fallback_gid);
            self.used_glyphs.entry(gid).or_insert(ch);
            out.extend_from_slice(&gid.to_be_bytes());
        }
        out
    }

    /// Computes horizontal advance width of `text` in PDF points at `font_size`.
    pub fn measure_width_pt(&self, text: &str, font_size: f32) -> f32 {
        let upem = f32::from(self.face.units_per_em().max(1));
        let mut total_units = 0.0f32;
        for ch in text.chars() {
            if let Some(gid) = self.face.glyph_index(ch)
                && let Some(adv) = self.face.glyph_hor_advance(gid)
            {
                total_units += f32::from(adv);
            } else {
                total_units += upem * 0.5;
            }
        }
        (total_units / upem) * font_size
    }

    /// Embeds the Type0 (`Identity-H`) + `CIDFontType2` + compressed `FontFile2` + `/ToUnicode`
    /// objects into `doc` and returns the root Type0 font `ObjectId`.
    pub fn embed_into_document(&self, doc: &mut lopdf::Document) -> Result<ObjectId, ConversionError> {
        let upem = f32::from(self.face.units_per_em().max(1));
        let scale = 1000.0 / upem;

        let bbox = self.face.global_bounding_box();
        let ascent = (f32::from(self.face.ascender()) * scale).round() as i64;
        let descent = (f32::from(self.face.descender()) * scale).round() as i64;
        let cap_height = self
            .face
            .capital_height()
            .map(|h| (f32::from(h) * scale).round() as i64)
            .unwrap_or((ascent as f32 * 0.72).round() as i64);

        // Compress the bundled TrueType font with FlateDecode.
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(DEJAVU_SANS_TTF).map_err(|err| {
            ConversionError::Engine(format!("failed compressing TrueType font stream: {err}"))
        })?;
        let compressed_ttf = encoder.finish().map_err(|err| {
            ConversionError::Engine(format!("failed finishing font compression: {err}"))
        })?;

        let font_file_id = doc.add_object(Stream::new(
            dictionary! {
                "Length1" => DEJAVU_SANS_TTF.len() as i64,
                "Filter" => "FlateDecode",
            },
            compressed_ttf,
        ));

        let descriptor_id = doc.add_object(dictionary! {
            "Type" => "FontDescriptor",
            "FontName" => "DejaVuSans",
            "Flags" => 32_i64,
            "FontBBox" => vec![
                Object::Integer((f32::from(bbox.x_min) * scale).round() as i64),
                Object::Integer((f32::from(bbox.y_min) * scale).round() as i64),
                Object::Integer((f32::from(bbox.x_max) * scale).round() as i64),
                Object::Integer((f32::from(bbox.y_max) * scale).round() as i64),
            ],
            "ItalicAngle" => 0_i64,
            "Ascent" => ascent,
            "Descent" => descent,
            "CapHeight" => cap_height,
            "StemV" => 80_i64,
            "FontFile2" => font_file_id,
        });

        // Build `/W` array for every used glyph ID so spacing is exact.
        let mut widths_array: Vec<Object> = Vec::new();
        let mut all_gids: BTreeSet<u16> = self.used_glyphs.keys().copied().collect();
        if let Some(space_gid) = self.face.glyph_index(' ') {
            all_gids.insert(space_gid.0);
        }
        for gid in all_gids {
            let adv_units = self
                .face
                .glyph_hor_advance(ttf_parser::GlyphId(gid))
                .map(|a| (f32::from(a) * scale).round() as i64)
                .unwrap_or(600);
            widths_array.push(Object::Integer(i64::from(gid)));
            widths_array.push(Object::Array(vec![Object::Integer(adv_units)]));
        }

        let cid_system_info = dictionary! {
            "Registry" => Object::string_literal("Adobe"),
            "Ordering" => Object::string_literal("Identity"),
            "Supplement" => 0_i64,
        };

        let cid_font_id = doc.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "CIDFontType2",
            "BaseFont" => "DejaVuSans",
            "CIDSystemInfo" => cid_system_info,
            "FontDescriptor" => descriptor_id,
            "CIDToGIDMap" => "Identity",
            "DW" => 600_i64,
            "W" => widths_array,
        });

        let tounicode_bytes = build_tounicode_cmap(&self.used_glyphs);
        let tounicode_id = doc.add_object(Stream::new(Dictionary::new(), tounicode_bytes));

        let type0_id = doc.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type0",
            "BaseFont" => "DejaVuSans",
            "Encoding" => "Identity-H",
            "DescendantFonts" => vec![Object::Reference(cid_font_id)],
            "ToUnicode" => tounicode_id,
        });

        Ok(type0_id)
    }
}

/// Builds a valid Adobe CMap `/ToUnicode` stream mapping every stamped 16-bit GID back to UTF-16BE.
fn build_tounicode_cmap(used_glyphs: &BTreeMap<u16, char>) -> Vec<u8> {
    let mut cmap = String::from(
        "/CIDInit /ProcSet findresource begin\n\
         12 dict begin\n\
         begincmap\n\
         /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
         /CMapName /Adobe-Identity-UCS def\n\
         /CMapType 2 def\n\
         1 begincodespacerange\n\
         <0000> <FFFF>\n\
         endcodespacerange\n",
    );

    let entries: Vec<(u16, char)> = used_glyphs.iter().map(|(&g, &c)| (g, c)).collect();
    for chunk in entries.chunks(100) {
        let _ = writeln!(cmap, "{} beginbfchar", chunk.len());
        for &(gid, ch) in chunk {
            let mut utf16 = [0u16; 2];
            let encoded = ch.encode_utf16(&mut utf16);
            let mut hex_uni = String::new();
            for unit in encoded {
                let _ = write!(hex_uni, "{unit:04X}");
            }
            let _ = writeln!(cmap, "<{gid:04X}> <{hex_uni}>");
        }
        cmap.push_str("endbfchar\n");
    }

    cmap.push_str(
        "endcmap\n\
         CMapName currentdict /CMap defineresource pop\n\
         end\n\
         end\n",
    );
    cmap.into_bytes()
}

