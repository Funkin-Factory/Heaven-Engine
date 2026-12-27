//! Bitmap fonts in AngelCode's XML format (`.fnt` + one page image), as Flixel's
//! `FlxBitmapFont.fromAngelCode` loads them.
//!
//! A [`BitmapFontText`] on a `Text2d` draws the text with the font's own pixels instead of the
//! rasterized TTF. The glyphs replace the ones Bevy laid out (`crate::ui::crisp_text`), so
//! colour, outline, anchor and render layers work as for any other text.

use std::collections::HashMap;
use std::sync::Arc;

use bevy::prelude::*;
use bevy::text::{GlyphAtlasInfo, Justify, PositionedGlyph, TextLayoutInfo};

use crate::core::render::texture_quality::{TextureLoad, load_texture};
use crate::mods::ModRegistry;

/// One character of the page image. Distances are in pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BitmapGlyph {
    pub rect: Rect,
    pub offset: Vec2,
    pub advance: f32,
}

/// Glyph table of a `.fnt` file.
#[derive(Debug, Clone, PartialEq)]
pub struct BitmapGlyphs {
    pub line_height: f32,
    pub glyphs: HashMap<char, BitmapGlyph>,
}

impl BitmapGlyphs {
    /// Parses the XML flavour of the format. `None` without a line height or any valid glyph;
    /// malformed characters are skipped.
    pub fn parse(xml: &str) -> Option<Self> {
        let line_height = tags(xml, "<common ")
            .find_map(|tag| number(tag, "lineHeight"))
            .filter(|h| *h > 0.0)?;
        let glyphs: HashMap<char, BitmapGlyph> = tags(xml, "<char ").filter_map(glyph).collect();
        (!glyphs.is_empty()).then_some(Self {
            line_height,
            glyphs,
        })
    }

    /// Whether every character of `text` can be drawn.
    pub fn covers(&self, text: &str) -> bool {
        text.chars()
            .all(|c| c == '\n' || self.glyphs.contains_key(&c))
    }

    /// Places `text` from the top left corner. Returns the glyphs with their line and top left
    /// position, and the size of the whole text.
    pub fn place(
        &self,
        text: &str,
        letter_spacing_px: f32,
        justify: Justify,
    ) -> (Vec<(BitmapGlyph, u32, Vec2)>, Vec2) {
        let width_of = |line: &str| {
            let advance: f32 = line
                .chars()
                .filter_map(|c| self.glyphs.get(&c))
                .map(|g| g.advance + letter_spacing_px)
                .sum();
            (advance - letter_spacing_px).max(0.0)
        };
        let width = text.split('\n').map(width_of).fold(0.0, f32::max);
        let mut placed = Vec::new();
        let mut line_count: u32 = 0;
        for line in text.split('\n') {
            let slack = width - width_of(line);
            let mut x = match justify {
                Justify::Center => (slack * 0.5).floor(),
                Justify::Right | Justify::End => slack,
                _ => 0.0,
            };
            let y = line_count as f32 * self.line_height;
            for glyph in line.chars().filter_map(|c| self.glyphs.get(&c)) {
                // Spaces have an empty rectangle.
                if !glyph.rect.is_empty() {
                    placed.push((*glyph, line_count, Vec2::new(x, y) + glyph.offset));
                }
                x += glyph.advance + letter_spacing_px;
            }
            line_count += 1;
        }
        (
            placed,
            Vec2::new(width, line_count as f32 * self.line_height),
        )
    }
}

/// Contents of every tag that starts with `open`.
fn tags<'a>(xml: &'a str, open: &'a str) -> impl Iterator<Item = &'a str> {
    xml.split(open)
        .skip(1)
        .map(|rest| rest.split_once('>').map_or(rest, |(tag, _)| tag))
}

fn number(tag: &str, key: &str) -> Option<f32> {
    let (_, rest) = tag.split_once(&format!("{key}=\""))?;
    let (value, _) = rest.split_once('"')?;
    value.trim().parse().ok().filter(|v: &f32| v.is_finite())
}

fn glyph(tag: &str) -> Option<(char, BitmapGlyph)> {
    // The leading space keeps `x` from matching the end of another attribute's name.
    let tag = format!(" {tag}");
    let get = |key: &str| number(&tag, &format!(" {key}"));
    let min = Vec2::new(get("x")?, get("y")?);
    let size = Vec2::new(get("width")?, get("height")?);
    if size.min_element() < 0.0 {
        return None;
    }
    Some((
        char::from_u32(get("id")? as u32)?,
        BitmapGlyph {
            rect: Rect::from_corners(min, min + size),
            offset: Vec2::new(get("xoffset")?, get("yoffset")?),
            advance: get("xadvance")?,
        },
    ))
}

/// Draws a `Text2d` without spans or wrap bounds with a bitmap font at its native size. The
/// `TextFont` stays the fallback for texts with characters the font lacks and for displays with
/// a scale factor, where the bitmap would be drawn too small.
#[derive(Component, Debug, Clone)]
pub struct BitmapFontText {
    pub glyphs: Arc<BitmapGlyphs>,
    pub page: Handle<Image>,
    pub letter_spacing_px: f32,
}

impl BitmapFontText {
    /// Loads `<base>.fnt` and `<base>.png` through the mods. A missing or broken font is
    /// reported and `None`.
    pub fn load(
        mods: &ModRegistry,
        asset_server: &AssetServer,
        base: &str,
        letter_spacing_px: f32,
    ) -> Option<Self> {
        let table_path = format!("{base}.fnt");
        let page_path = format!("{base}.png");
        let xml = match mods.read_to_string(&table_path) {
            Ok(xml) => xml,
            Err(e) => {
                crate::core::missing_assets::report_unresolved(table_path, e.to_string());
                return None;
            }
        };
        let Some(glyphs) = BitmapGlyphs::parse(&xml) else {
            warn!("'{table_path}' is not an AngelCode XML font; using the TTF instead");
            return None;
        };
        let Some(page) = mods.resolve_asset_server_path(&page_path) else {
            crate::core::missing_assets::report_unresolved(page_path, "not found");
            return None;
        };
        let opts = TextureLoad {
            keep_uncompressed: true,
            ..TextureLoad::PLAIN
        };
        Some(Self {
            glyphs: Arc::new(glyphs),
            page: load_texture(asset_server, page, opts),
            letter_spacing_px,
        })
    }

    /// Replaces the glyphs Bevy laid out for `text`. Returns whether it did.
    pub(super) fn apply(&self, text: &str, justify: Justify, info: &mut TextLayoutInfo) -> bool {
        // Without laid out glyphs the font is still loading, and the renderer would index the
        // text's sections before they exist.
        if info.glyphs.is_empty() || info.scale_factor != 1.0 || !self.glyphs.covers(text) {
            return false;
        }
        let (placed, size) = self.glyphs.place(text, self.letter_spacing_px, justify);
        info.glyphs = placed
            .into_iter()
            .map(|(glyph, line_index, top_left)| PositionedGlyph {
                position: top_left + glyph.rect.size() * 0.5,
                atlas_info: GlyphAtlasInfo {
                    texture: self.page.id(),
                    rect: glyph.rect,
                    offset: Vec2::ZERO,
                    is_alpha_mask: true,
                },
                section_index: 0,
                line_index,
            })
            .collect();
        info.run_geometry.clear();
        info.size = size;
        true
    }
}
