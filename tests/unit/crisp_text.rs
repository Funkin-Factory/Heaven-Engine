use bevy::prelude::*;
use bevy::sprite::Anchor;
use bevy::text::{FontHinting, GlyphAtlasInfo, Justify, PositionedGlyph, TextLayoutInfo};

use crate::ui::bitmap_font::{BitmapFontText, BitmapGlyphs};
use crate::ui::crisp_text::{align_glyphs_to_pixels, corner_shift};

const FNT: &str = r#"<?xml version="1.0"?><font><common lineHeight="18" base="14"/><chars count="4">
<!-- < --><char id="32" x="0" y="0" width="0" height="0" xoffset="0" yoffset="0" xadvance="10" page="0"/>
<char id="65" x="27" y="32" width="11" height="14" xoffset="-1" yoffset="2" xadvance="10" page="0"/>
<char id="66" x="39" y="32" width="8" height="14" xoffset="1" yoffset="2" xadvance="10" page="0"/>
<char id="67" x="oops" y="32" width="8" height="14" xoffset="1" yoffset="2" xadvance="10" page="0"/>
</chars></font>"#;

fn laid_out_glyph(position: Vec2, size: Vec2) -> PositionedGlyph {
    PositionedGlyph {
        position,
        atlas_info: GlyphAtlasInfo {
            texture: AssetId::default(),
            rect: Rect::from_corners(Vec2::ZERO, size),
            offset: Vec2::ZERO,
            is_alpha_mask: true,
        },
        section_index: 0,
        line_index: 0,
    }
}

fn app() -> App {
    let mut app = App::new();
    app.register_required_components::<Text2d, crate::ui::crisp_text::GlyphShift>()
        .add_systems(Update, align_glyphs_to_pixels);
    app
}

fn layout(glyphs: Vec<PositionedGlyph>, size: Vec2) -> TextLayoutInfo {
    TextLayoutInfo {
        scale_factor: 1.0,
        glyphs,
        size,
        ..default()
    }
}

/// Left/top edges of the drawn glyphs relative to the entity, in pixels (y down).
fn edges(app: &App, text: Entity) -> Vec<Vec2> {
    let info = app.world().get::<TextLayoutInfo>(text).unwrap();
    let anchor = app.world().get::<Anchor>(text).unwrap();
    let corner = (Anchor::TOP_LEFT.0 - anchor.0) * info.size * Vec2::new(1.0, -1.0);
    info.glyphs
        .iter()
        .map(|g| corner + g.position - g.atlas_info.rect.size() * 0.5)
        .collect()
}

#[test]
fn glyphs_sit_on_whole_pixels_and_follow_anchor_changes() {
    let mut app = app();
    let size = Vec2::new(31.0, 17.0);
    let glyphs = vec![
        laid_out_glyph(Vec2::new(5.9, 8.3), Vec2::new(11.0, 14.0)),
        laid_out_glyph(Vec2::new(18.2, 8.3), Vec2::new(8.0, 13.0)),
    ];
    let text = app
        .world_mut()
        .spawn((Text2d::new("AB"), Anchor::CENTER, layout(glyphs, size)))
        .id();
    app.update();
    assert_eq!(
        app.world().get::<FontHinting>(text),
        Some(&FontHinting::Disabled),
        "hinting deforms small VCR text"
    );
    let centered = edges(&app, text);
    for edge in &centered {
        assert_eq!(*edge, edge.round(), "{centered:?}");
    }

    // Nothing changed: the glyphs must not drift.
    app.update();
    assert_eq!(edges(&app, text), centered);

    // The same layout with other anchors: still on the grid, with the same spacing.
    for anchor in [Anchor::TOP_LEFT, Anchor::BOTTOM_RIGHT, Anchor::CENTER] {
        app.world_mut().entity_mut(text).insert(anchor);
        app.update();
        let moved = edges(&app, text);
        for edge in &moved {
            assert_eq!(*edge, edge.round(), "{anchor:?}: {moved:?}");
        }
        assert_eq!(moved[1] - moved[0], centered[1] - centered[0]);
    }
    assert_eq!(edges(&app, text), centered);
}

#[test]
fn corner_shift_is_zero_when_the_corner_is_already_on_a_pixel() {
    assert_eq!(
        corner_shift(Anchor::TOP_LEFT, Vec2::new(31.0, 17.0)),
        Vec2::ZERO
    );
    assert_eq!(
        corner_shift(Anchor::CENTER, Vec2::new(30.0, 18.0)),
        Vec2::ZERO
    );
    assert_eq!(
        corner_shift(Anchor::CENTER, Vec2::new(31.0, 18.0)),
        Vec2::new(0.5, 0.0)
    );
}

#[test]
fn angelcode_font_is_parsed_and_placed() {
    let font = BitmapGlyphs::parse(FNT).expect("valid font");
    assert_eq!(font.line_height, 18.0);
    assert_eq!(font.glyphs.len(), 3, "the malformed character is skipped");
    assert!(font.covers("A B\nA") && !font.covers("AC"));

    let (placed, size) = font.place("A B\nB", -1.0, Justify::Right);
    assert_eq!(size, Vec2::new(28.0, 36.0));
    let corners: Vec<(u32, Vec2)> = placed.iter().map(|(_, line, pos)| (*line, *pos)).collect();
    assert_eq!(
        corners,
        [
            (0, Vec2::new(-1.0, 2.0)),
            (0, Vec2::new(19.0, 2.0)),
            (1, Vec2::new(19.0, 20.0)),
        ]
    );

    assert!(BitmapGlyphs::parse("").is_none());
    assert!(BitmapGlyphs::parse(r#"<common lineHeight="18"/>"#).is_none());
}

#[test]
fn bitmap_glyphs_replace_the_ttf_only_when_the_font_has_every_character() {
    let mut app = app();
    let bitmap = BitmapFontText {
        glyphs: std::sync::Arc::new(BitmapGlyphs::parse(FNT).unwrap()),
        page: Handle::default(),
        letter_spacing_px: -1.0,
    };
    let ttf = || vec![laid_out_glyph(Vec2::new(5.5, 7.0), Vec2::new(9.0, 12.0)); 2];
    let mut spawn = |text: &str, glyphs, scale_factor| {
        let mut info = layout(glyphs, Vec2::new(20.0, 16.0));
        info.scale_factor = scale_factor;
        app.world_mut()
            .spawn((Text2d::new(text), Anchor::TOP_LEFT, bitmap.clone(), info))
            .id()
    };
    let covered = spawn("AB", ttf(), 1.0);
    let uncovered = spawn("AÑ", ttf(), 1.0);
    let scaled = spawn("AB", ttf(), 2.0);
    let not_laid_out = spawn("AB", Vec::new(), 1.0);
    app.update();

    let first_width = |e| {
        let info = app.world().get::<TextLayoutInfo>(e).unwrap();
        info.glyphs.first().map(|g| g.atlas_info.rect.width())
    };
    assert_eq!(first_width(covered), Some(11.0));
    assert_eq!(first_width(uncovered), Some(9.0));
    assert_eq!(first_width(scaled), Some(9.0));
    assert_eq!(first_width(not_laid_out), None);
    assert_eq!(
        edges(&app, covered),
        [Vec2::new(-1.0, 2.0), Vec2::new(10.0, 2.0)]
    );
}

/// The HUD's font from the base assets covers what the score text writes.
#[test]
fn base_score_font_covers_the_hud_texts() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/ui/fonts/vcr-bmp.fnt");
    let font = BitmapGlyphs::parse(&std::fs::read_to_string(path).unwrap()).unwrap();
    for text in [
        "Score: -1,234,567 | 98.76% | Breaks: 6 | Loss",
        crate::play::plugin::BOTPLAY_TEXT,
        "REPLAY 1.5x",
    ] {
        assert!(font.covers(text), "{text}");
    }
}
