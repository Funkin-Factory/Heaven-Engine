//! Sharp `Text2d` rendering, close to how V-Slice's `FlxText` looks.
//!
//! Bevy places the antialiased glyphs of a `Text2d` at fractional pixels, where the linear
//! sampler smears every stem over two of them. This plugin moves the glyphs of each layout to
//! whole pixels measured from the entity's origin. The entity's own position is not rounded, so
//! moving and scaled texts stay smooth.
//!
//! Hinting stays off, Bevy's default for `Text2d`: with it, swash draws the VCR font's curves as
//! steps, and at 14 px some letters of a line come out shorter than others.

use bevy::camera::visibility::VisibilitySystems;
use bevy::prelude::*;
use bevy::sprite::{Anchor, update_text2d_layout};
use bevy::text::{TextBounds, TextLayoutInfo};

use super::bitmap_font::BitmapFontText;

/// Part of a pixel the glyphs were moved by to put the text's corner on the grid.
#[derive(Component, Debug, Clone, Copy, Default, PartialEq)]
pub struct GlyphShift(pub Vec2);

pub struct CrispTextPlugin;

impl Plugin for CrispTextPlugin {
    fn build(&self, app: &mut App) {
        app.register_required_components::<Text2d, GlyphShift>()
            .add_systems(
                PostUpdate,
                align_glyphs_to_pixels
                    .after(update_text2d_layout)
                    .before(VisibilitySystems::CalculateBounds),
            );
    }
}

/// Shift that puts the top left corner of a text of `size_px` on a whole pixel, in the layout's
/// space (y down).
pub fn corner_shift(anchor: Anchor, size_px: Vec2) -> Vec2 {
    let corner = (Anchor::TOP_LEFT.as_vec() - anchor.as_vec()) * size_px * Vec2::new(1.0, -1.0);
    (corner + 0.5).floor() - corner
}

type AlignedText<'a> = (
    &'a Text2d,
    &'a TextLayout,
    &'a Anchor,
    &'a TextBounds,
    &'a mut TextLayoutInfo,
    &'a mut GlyphShift,
    Option<&'a BitmapFontText>,
);

type AlignmentChanged = Or<(
    Changed<TextLayoutInfo>,
    Changed<Anchor>,
    Changed<TextBounds>,
)>;

/// Swaps in bitmap glyphs, then moves every glyph to whole pixels.
pub fn align_glyphs_to_pixels(mut texts: Query<AlignedText, AlignmentChanged>) {
    for (text, layout, anchor, bounds, mut info, mut shift, bitmap) in &mut texts {
        // A new layout has fresh positions; otherwise only the anchor moved and the glyphs
        // still carry the previous shift.
        let new_layout = info.is_changed();
        let old_shift = if new_layout { Vec2::ZERO } else { shift.0 };
        // Writing must not look like a new layout on the next frame.
        let info = info.bypass_change_detection();
        if new_layout
            && let Some(bitmap) = bitmap
            && bounds.width.is_none()
        {
            bitmap.apply(&text.0, layout.justify, info);
        }
        let size_px = Vec2::new(
            bounds.width.map_or(info.size.x, |w| w * info.scale_factor),
            bounds.height.map_or(info.size.y, |h| h * info.scale_factor),
        );
        let new_shift = corner_shift(*anchor, size_px);
        for glyph in &mut info.glyphs {
            let half = glyph.atlas_info.rect.size() * 0.5;
            let corner = (glyph.position - half - old_shift + 0.5).floor();
            glyph.position = corner + half + new_shift;
        }
        shift.0 = new_shift;
    }
}
