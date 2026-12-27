//! The two lists of mods (V-Slice `ModMenuItemList` and `ModMenuItem`): where every card goes,
//! how it gets there, and the scroll bars.
//!
//! Texts cannot be clipped to a pixel, so an offscreen camera draws them all to one texture and
//! each card shows the part of it that is inside its box.

use bevy::camera::visibility::RenderLayers;
use bevy::camera::{ClearColorConfig, RenderTarget};
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::prelude::*;
use bevy::render::render_resource::TextureFormat;
use bevy::sprite::Anchor;
use bevy::text::{TextBounds, TextLayoutInfo};

use super::model::{BASE_GAME, Card, Dir, Focus, ModLists};
use super::{MenuIo, ModMenuEntity, Z_LIST};
use crate::ui::char_select::atlas::ActorPiece;
use crate::ui::freeplay::vslice::title_window;
use crate::ui::genesis_style::{flx, png_file_size, vcr_text};
use crate::utils::easing::EaseKind;

/// Corner of the cards in their box, and from one to the next.
const CARD_X: f32 = 40.0;
pub(crate) const CARD_Y: f32 = 60.0;
pub(crate) const STRIDE: f32 = 112.0;
const CARD_W: f32 = 326.0;
pub(crate) const CARD_H: f32 = 96.0;
const TEXT_X: f32 = CARD_H + 8.0;
const TEXT_W: f32 = 216.0;
const TITLE_H: f32 = 42.0;
const DESCRIPTION_Y: f32 = 36.0;
const DESCRIPTION_H: f32 = CARD_H - DESCRIPTION_Y;
/// `FlxText` leaves this much around its text.
const GUTTER: f32 = 2.0;
/// Part of a box that shows cards: from this far under its top, and this much shorter.
const VIEW_TOP: f32 = 60.0;
const VIEW_LESS: f32 = 75.0;

const SCROLL_LERP: f32 = 16.0;
const SELECTED_ALPHA: f32 = 0.25;
const FLASH_S: f32 = 0.5;
const SLIDE_PX: f32 = 14.0;
const SLIDE_LERP: f32 = 20.0;
const FADE_IN_S: f32 = 0.5;
const REFLOW_S: f32 = 0.28;
const FLIGHT_S: f32 = 0.2;
const NUDGE_PX: f32 = 14.0;
/// Going and coming back.
const NUDGE_S: [f32; 2] = [0.07, 0.12];

const TRACK_COLOR: Color = Color::srgba(0.227, 0.224, 0.243, 0.6);
const THUMB_COLOR: Color = Color::srgba(0.341, 0.337, 0.353, 0.95);
const PROBLEM_COLOR: Color = Color::srgb(1.0, 0.0, 0.0);
const PROBLEM_TITLE_COLOR: Color = Color::srgb(0.5, 0.5, 0.5);

/// Render layer of the offscreen texts (Freeplay's titles use 26).
const TEXT_LAYER: usize = 25;
const CELL_H: f32 = 256.0;
const CELL_W: [f32; 2] = [240.0, 1024.0];
const CELL_ROWS: usize = 32;
/// Upper bound of a letter's advance at the title size.
const TITLE_LETTER_W: f32 = 30.0;
/// Letters of a description that can matter: only three lines show.
const DESCRIPTION_LETTERS: usize = 150;

const MOD_ICONS: [&str; 2] = ["_polymod_icon.png", "icon.png"];

/// Signs FunkinLingLong does not have; VCR draws them.
const OTHER_FONT_SIGNS: &str = "$%&*+/:;<=>@\\^_`{|}~";

/// Splits a text into runs of one font; `true` for the ones VCR draws.
pub(crate) fn font_runs(text: &str) -> Vec<(bool, String)> {
    let mut runs: Vec<(bool, String)> = Vec::new();
    for letter in text.chars() {
        let other = OTHER_FONT_SIGNS.contains(letter);
        match runs.last_mut() {
            Some((last, run)) if *last == other => run.push(letter),
            _ => runs.push((other, letter.to_string())),
        }
    }
    runs
}

/// Rows of a card `height` tall at `y` that are inside `view` (top and bottom): how many are
/// cut at its top, and how many show.
pub(crate) fn visible_rows(y: f32, height: f32, view: Option<[f32; 2]>) -> Option<(f32, f32)> {
    let Some([top, bottom]) = view else {
        return Some((0.0, height));
    };
    let cut = (top - y).max(0.0);
    let shown = (bottom - y).min(height) - cut;
    (shown > 0.0).then_some((cut, shown))
}

/// Lowest scroll that still fills a view `view_h` tall with `count` cards.
pub(crate) fn min_scroll(count: usize, view_h: f32) -> f32 {
    let content = STRIDE * (count.max(1) - 1) as f32 + CARD_H;
    (view_h - CARD_Y - content).min(0.0)
}

/// Scroll that shows the whole card with `above` cards over it, starting from `scroll`.
pub(crate) fn scroll_to(above: usize, scroll: f32, view_h: f32) -> f32 {
    let y = CARD_Y + STRIDE * above as f32 + scroll;
    if y < CARD_Y {
        scroll + CARD_Y - y
    } else if y + CARD_H > view_h {
        scroll - (y + CARD_H - view_h)
    } else {
        scroll
    }
}

/// A box of the screen with one of the lists.
struct Column {
    pos: [f32; 2],
    height: f32,
    scroll: f32,
    target: f32,
    /// Track and thumb.
    bar: [Entity; 2],
}

impl Column {
    fn view_h(&self) -> f32 {
        self.height - VIEW_LESS
    }

    fn view(&self) -> [f32; 2] {
        let top = self.pos[1] + VIEW_TOP;
        [top, top + self.view_h()]
    }

    /// Track and thumb: top and height from the top of the box; `None` when all cards fit.
    fn bar_rows(&self, count: usize) -> Option<[[f32; 2]; 2]> {
        let span = self.view_h() - CARD_Y;
        let content = STRIDE * (count.max(1) - 1) as f32 + CARD_H;
        if content <= span {
            return None;
        }
        let top = CARD_Y - 42.0;
        let track = (self.view_h() + 60.0 - top).max(1.0);
        let thumb = (track * span / content).max(24.0).min(track);
        let progress = (self.scroll / min_scroll(count, self.view_h())).clamp(0.0, 1.0);
        Some([[top, track], [top + progress * (track - thumb), thumb]])
    }
}

/// A move to the card's place, which may move meanwhile.
#[derive(Debug, Clone, Copy)]
struct Flight {
    from: [f32; 2],
    elapsed_s: f32,
    duration_s: f32,
    ease: EaseKind,
}

struct CardView {
    card: usize,
    side: Focus,
    pos: [f32; 2],
    flight: Option<Flight>,
    /// Flies to the other box, over everything.
    crossing: bool,
    /// Seconds since it appeared, was accepted, was selected and was pushed against its limit
    /// (with the direction).
    shown_s: f32,
    flash_s: Option<f32>,
    selected_s: Option<f32>,
    nudge: Option<(f32, f32)>,
    slide: [f32; 2],
    icon_size: Vec2,
    background: Entity,
    icon: Entity,
    title: Entity,
    description: Entity,
    title_text: Entity,
}

pub(super) type CardSprites<'w, 's> = Query<
    'w,
    's,
    (
        &'static mut Sprite,
        &'static mut Transform,
        &'static mut Visibility,
    ),
    (With<CardSprite>, Without<ActorPiece>),
>;

/// Sprites of the lists.
#[derive(Component)]
pub(super) struct CardSprite;

/// Offscreen texts, their camera and everything of the cards: made again with the cards.
#[derive(Component)]
struct CardPart;

pub(super) struct CardsView {
    columns: [Column; 2],
    cards: Vec<CardView>,
    /// Entities to remove with the cards.
    parts: Vec<Entity>,
    cell_w: f32,
}

fn column_of(side: Focus) -> usize {
    usize::from(side == Focus::Enabled)
}

impl CardsView {
    /// `boxes` are the corners of the disabled and enabled boxes; `box_h` is their height.
    pub(super) fn new(commands: &mut Commands, boxes: [[f32; 2]; 2], box_h: f32) -> Self {
        let columns = boxes.map(|pos| Column {
            pos,
            height: box_h,
            scroll: 0.0,
            target: 0.0,
            bar: [(TRACK_COLOR, 0.0), (THUMB_COLOR, 0.01)].map(|(color, z)| {
                commands
                    .spawn((
                        Sprite::from_color(color, Vec2::ONE),
                        Anchor::TOP_LEFT,
                        Transform::from_xyz(0.0, 0.0, Z_LIST + 0.3 + z),
                        Visibility::Hidden,
                        CardSprite,
                        ModMenuEntity,
                    ))
                    .id()
            }),
        });
        Self {
            columns,
            cards: Vec::new(),
            parts: Vec::new(),
            cell_w: CELL_W[0],
        }
    }

    /// Makes the cards of `lists`; the ones already on screen stay where they are and the
    /// `added` ones fade in. `fonts`: the menu's, and the one with the signs it does not have.
    pub(super) fn rebuild(
        &mut self,
        lists: &ModLists,
        added: &[usize],
        fonts: &[Handle<Font>; 2],
        commands: &mut Commands,
        io: &mut MenuIo,
    ) {
        for entity in self.parts.drain(..) {
            commands.entity(entity).despawn();
        }
        let before = std::mem::take(&mut self.cards);
        let shown: Vec<(usize, Focus)> = [Focus::Disabled, Focus::Enabled]
            .into_iter()
            .flat_map(|side| list_of(lists, side).iter().map(move |card| (*card, side)))
            .collect();
        let longest = shown
            .iter()
            .filter_map(|(card, _)| lists.cards.get(*card))
            .map(|card| card.title.chars().count())
            .max()
            .unwrap_or(0);
        self.cell_w = (longest as f32 * TITLE_LETTER_W)
            .clamp(CELL_W[0], CELL_W[1])
            .ceil();
        let size = Vec2::new(
            self.cell_w * shown.len().div_ceil(CELL_ROWS).max(1) as f32,
            CELL_H * shown.len().clamp(1, CELL_ROWS) as f32,
        );
        let texture = io.images.add(Image::new_target_texture(
            size.x as u32,
            size.y as u32,
            TextureFormat::Rgba8UnormSrgb,
            None,
        ));
        let layer = RenderLayers::layer(TEXT_LAYER);
        self.parts.push(
            commands
                .spawn((
                    Camera2d,
                    Camera {
                        order: -5,
                        // Transparent white: blending white text over it keeps straight alpha.
                        clear_color: ClearColorConfig::Custom(Color::WHITE.with_alpha(0.0)),
                        ..default()
                    },
                    RenderTarget::from(texture.clone()),
                    Msaa::Off,
                    Tonemapping::None,
                    layer.clone(),
                    CardPart,
                    ModMenuEntity,
                ))
                .id(),
        );
        for (slot, (index, side)) in shown.into_iter().enumerate() {
            let Some(card) = lists.cards.get(index) else {
                continue;
            };
            let [title_text, description_text] =
                self.texts(slot, card, size, fonts, &layer, commands);
            let (icon, icon_size) = icon_of(index, card, io);
            let mut sprite = |image: Handle<Image>, z: f32| {
                commands
                    .spawn((
                        Sprite { image, ..default() },
                        Anchor::TOP_LEFT,
                        Transform::from_xyz(0.0, 0.0, Z_LIST + z),
                        Visibility::Hidden,
                        CardSprite,
                        CardPart,
                        ModMenuEntity,
                    ))
                    .id()
            };
            let view = CardView {
                card: index,
                side,
                pos: [0.0; 2],
                flight: None,
                crossing: false,
                shown_s: if added.contains(&index) {
                    0.0
                } else {
                    FADE_IN_S
                },
                flash_s: added.contains(&index).then_some(0.0),
                selected_s: None,
                nudge: None,
                slide: [0.0; 2],
                icon_size,
                background: sprite(Handle::default(), 0.0),
                icon: sprite(icon, 0.1),
                title: sprite(texture.clone(), 0.2),
                description: sprite(texture.clone(), 0.2),
                title_text,
            };
            self.parts.extend([
                view.background,
                view.icon,
                view.title,
                view.description,
                title_text,
                description_text,
            ]);
            self.cards.push(view);
        }
        for column in 0..2 {
            let side = [Focus::Disabled, Focus::Enabled][column];
            let count = list_of(lists, side).len();
            let column = &mut self.columns[column];
            column.target = column.target.max(min_scroll(count, column.view_h()));
        }
        self.reveal(lists);
        if before.is_empty() {
            for column in &mut self.columns {
                column.scroll = column.target;
            }
        }
        for index in 0..self.cards.len() {
            let place = self.place(index, lists);
            let Some(view) = self.cards.get_mut(index) else {
                continue;
            };
            view.pos = place;
            if let Some(old) = before.iter().find(|old| old.card == view.card) {
                view.pos = old.pos;
                view.flight = Some(Flight {
                    from: old.pos,
                    elapsed_s: 0.0,
                    duration_s: REFLOW_S,
                    ease: EaseKind::Linear,
                });
            }
        }
    }

    /// The offscreen title and description of a card.
    fn texts(
        &self,
        slot: usize,
        card: &Card,
        sheet: Vec2,
        fonts: &[Handle<Font>; 2],
        layer: &RenderLayers,
        commands: &mut Commands,
    ) -> [Entity; 2] {
        let cell = self.cell(slot);
        let (description, size) = match &card.problem {
            Some(problem) => (problem.as_str(), 16.0),
            None => (card.description.as_str(), 20.0),
        };
        let description: String = description.chars().take(DESCRIPTION_LETTERS).collect();
        [
            (card.title.replace('\n', " "), 30.0, 0.0),
            (description, size, TITLE_H),
        ]
        .map(|(text, size, y)| {
            let pos = Vec3::new(
                cell.x + GUTTER - sheet.x * 0.5,
                sheet.y * 0.5 - cell.y - y - GUTTER,
                0.0,
            );
            let mut entity = commands.spawn((
                vcr_text(
                    &fonts[0],
                    "",
                    size,
                    Color::WHITE,
                    Anchor::TOP_LEFT,
                    Justify::Left,
                    pos,
                ),
                layer.clone(),
                CardPart,
                ModMenuEntity,
            ));
            if y > 0.0 {
                entity.insert(TextBounds::new_horizontal(TEXT_W - 2.0 * GUTTER));
            }
            entity.with_children(|spans| {
                for (other, run) in font_runs(&text) {
                    let (font, size) = if other {
                        (&fonts[1], size * 0.75)
                    } else {
                        (&fonts[0], size)
                    };
                    spans.spawn((
                        TextSpan::new(run),
                        TextFont {
                            font: font.clone().into(),
                            font_size: FontSize::Px(size),
                            ..default()
                        },
                        TextColor(Color::WHITE),
                    ));
                }
            });
            entity.id()
        })
    }

    fn cell(&self, slot: usize) -> Vec2 {
        Vec2::new(
            (slot / CELL_ROWS) as f32 * self.cell_w,
            (slot % CELL_ROWS) as f32 * CELL_H,
        )
    }

    /// Where a card belongs now.
    fn place(&self, index: usize, lists: &ModLists) -> [f32; 2] {
        let Some(view) = self.cards.get(index) else {
            return [0.0; 2];
        };
        let list = list_of(lists, view.side);
        let row = list.iter().position(|c| *c == view.card).unwrap_or(0);
        let column = &self.columns[column_of(view.side)];
        [
            column.pos[0] + CARD_X,
            column.pos[1] + CARD_Y + STRIDE * (list.len() - 1 - row) as f32 + column.scroll,
        ]
    }

    /// Scrolls to the selected card.
    pub(super) fn reveal(&mut self, lists: &ModLists) {
        if let Some(card) = lists.selected() {
            self.reveal_card(lists, card, lists.focus);
        }
    }

    fn reveal_card(&mut self, lists: &ModLists, card: usize, side: Focus) {
        let list = list_of(lists, side);
        if let Some(row) = list.iter().position(|c| *c == card) {
            let column = &mut self.columns[column_of(side)];
            let view_h = column.view_h();
            column.target = scroll_to(list.len() - 1 - row, column.target, view_h)
                .clamp(min_scroll(list.len(), view_h), 0.0);
        }
    }

    /// The selection moved `from` a direction: the highlight of the new card arrives with it.
    pub(super) fn slide(&mut self, lists: &ModLists, dir: Dir) {
        let selected = lists.selected();
        if let Some(view) = self.cards.iter_mut().find(|v| Some(v.card) == selected) {
            view.slide = match dir {
                Dir::Up => [0.0, SLIDE_PX],
                Dir::Down => [0.0, -SLIDE_PX],
                Dir::Left => [SLIDE_PX, 0.0],
                Dir::Right => [-SLIDE_PX, 0.0],
            };
        }
    }

    pub(super) fn flash(&mut self, card: Option<usize>) {
        if let Some(view) = self.cards.iter_mut().find(|v| Some(v.card) == card) {
            view.flash_s = Some(0.0);
        }
    }

    pub(super) fn nudge(&mut self, card: Option<usize>, up: bool) {
        if let Some(view) = self.cards.iter_mut().find(|v| Some(v.card) == card) {
            view.nudge = Some((0.0, if up { -1.0 } else { 1.0 }));
        }
    }

    /// The lists changed: every card flies to its new place.
    pub(super) fn rearrange(&mut self, lists: &ModLists) {
        let mut landed = Vec::new();
        for view in &mut self.cards {
            let side = if lists.enabled.contains(&view.card) {
                Focus::Enabled
            } else {
                Focus::Disabled
            };
            let crosses = side != view.side;
            if crosses {
                landed.push((view.card, side));
            }
            view.side = side;
            view.crossing |= crosses;
            view.nudge = None;
            let (duration_s, ease) = if view.crossing {
                (FLIGHT_S, EaseKind::QuadOut)
            } else {
                (REFLOW_S, EaseKind::QuartOut)
            };
            view.flight = Some(Flight {
                from: view.pos,
                elapsed_s: 0.0,
                duration_s,
                ease,
            });
        }
        for (column, side) in [Focus::Disabled, Focus::Enabled].into_iter().enumerate() {
            let column = &mut self.columns[column];
            let lowest = min_scroll(list_of(lists, side).len(), column.view_h());
            column.target = column.target.max(lowest);
        }
        for (card, side) in landed {
            self.reveal_card(lists, card, side);
        }
        self.reveal(lists);
        // The cards fly to where the lists will be.
        for column in &mut self.columns {
            column.scroll = column.target;
        }
    }

    pub(super) fn update(
        &mut self,
        dt_s: f32,
        lists: &ModLists,
        sprites: &mut CardSprites,
        texts: &Query<&TextLayoutInfo>,
    ) {
        for (index, side) in [Focus::Disabled, Focus::Enabled].into_iter().enumerate() {
            let column = &mut self.columns[index];
            let left = column.target - column.scroll;
            column.scroll = if left.abs() > 0.1 {
                column.scroll + left * (SCROLL_LERP * dt_s).min(1.0)
            } else {
                column.target
            };
            let rows = column.bar_rows(list_of(lists, side).len());
            for (part, entity) in column.bar.into_iter().enumerate() {
                let Ok((mut sprite, mut tf, mut vis)) = sprites.get_mut(entity) else {
                    continue;
                };
                *vis = if rows.is_some() {
                    Visibility::Visible
                } else {
                    Visibility::Hidden
                };
                if let Some([y, height]) = rows.and_then(|rows| rows.get(part).copied()) {
                    let x = column.pos[0] + CARD_X * 0.5 - 5.0;
                    tf.translation = flx(x, column.pos[1] + y, tf.translation.z);
                    sprite.custom_size = Some(Vec2::new(10.0, height));
                }
            }
        }
        let selected = lists.selected();
        for index in 0..self.cards.len() {
            let place = self.place(index, lists);
            let cell = self.cell(index);
            let Some(view) = self.cards.get_mut(index) else {
                continue;
            };
            view.advance(dt_s, place, selected == Some(view.card));
            let clip = self.columns[column_of(view.side)].view();
            let title_w = texts.get(view.title_text).map_or(0.0, |info| info.size.x);
            let problem = lists
                .cards
                .get(view.card)
                .is_some_and(|card| card.problem.is_some());
            view.draw(
                (!view.crossing).then_some(clip),
                cell,
                title_w,
                problem,
                sprites,
            );
        }
    }
}

fn list_of(lists: &ModLists, side: Focus) -> &[usize] {
    if side == Focus::Enabled {
        &lists.enabled
    } else {
        &lists.disabled
    }
}

/// A card's icon and its size.
fn icon_of(index: usize, card: &Card, io: &MenuIo) -> (Handle<Image>, Vec2) {
    let own = card.root.as_ref().and_then(|root| {
        MOD_ICONS.iter().find_map(|name| {
            let path = root.join(name);
            Some((png_file_size(&path)?, path))
        })
    });
    let shared = || {
        let name = if index == BASE_GAME {
            "base-icon"
        } else {
            "fallback-icon"
        };
        let path = io.mods.resolve_file(&format!("ui/mods/{name}.png"))?;
        Some((png_file_size(&path)?, path))
    };
    match own.or_else(shared) {
        Some((size, path)) => (
            crate::play::characters::asset_cache::load_gpu_only_texture(
                &io.asset_server,
                io.mods.to_asset_server_path(&path),
                false,
            ),
            size,
        ),
        None => (Handle::default(), Vec2::ONE),
    }
}

impl CardView {
    fn advance(&mut self, dt_s: f32, place: [f32; 2], selected: bool) {
        self.shown_s += dt_s;
        self.selected_s = selected.then(|| self.selected_s.map_or(0.0, |s| s + dt_s));
        self.flash_s = self.flash_s.map(|s| s + dt_s).filter(|s| *s < FLASH_S);
        for slide in &mut self.slide {
            *slide -= *slide * (SLIDE_LERP * dt_s).min(1.0);
            if slide.abs() < 0.1 {
                *slide = 0.0;
            }
        }
        self.pos = place;
        if let Some(flight) = &mut self.flight {
            flight.elapsed_s += dt_s;
            let t = flight.elapsed_s / flight.duration_s;
            if t < 1.0 {
                let eased = flight.ease.eval(f64::from(t)) as f32;
                for (axis, pos) in self.pos.iter_mut().enumerate() {
                    *pos = flight.from[axis] + (place[axis] - flight.from[axis]) * eased;
                }
            } else {
                self.flight = None;
                self.crossing = false;
            }
        }
        self.nudge = self
            .nudge
            .map(|(s, dir)| (s + dt_s, dir))
            .filter(|(s, _)| *s < NUDGE_S[0] + NUDGE_S[1]);
        if let Some((s, dir)) = self.nudge {
            let ease =
                |s: f32, duration_s: f32| EaseKind::QuadOut.eval(f64::from(s / duration_s)) as f32;
            let pushed = if s < NUDGE_S[0] {
                ease(s, NUDGE_S[0])
            } else {
                1.0 - ease(s - NUDGE_S[0], NUDGE_S[1])
            };
            self.pos[1] += dir * NUDGE_PX * pushed;
        }
    }

    fn draw(
        &self,
        clip: Option<[f32; 2]>,
        cell: Vec2,
        title_w: f32,
        problem: bool,
        sprites: &mut CardSprites,
    ) {
        let [x, y] = self.pos;
        let z = if self.crossing { 1.0 } else { 0.0 };
        let shown = EaseKind::QuadOut.eval(f64::from(self.shown_s / FADE_IN_S)) as f32;
        let resting = if self.selected_s.is_some() {
            SELECTED_ALPHA
        } else {
            0.0
        };
        let highlight = self.flash_s.map_or(resting, |s| {
            1.0 + (resting - 1.0) * EaseKind::QuintOut.eval(f64::from(s / FLASH_S)) as f32
        });
        let mut part = |entity: Entity,
                        at: [f32; 2],
                        size: Vec2,
                        color: Color,
                        texels: Option<(Vec2, f32)>,
                        z: f32| {
            let Ok((mut sprite, mut tf, mut vis)) = sprites.get_mut(entity) else {
                return;
            };
            let rows = visible_rows(at[1], size.y, clip);
            let Some((cut, rows)) = rows.filter(|_| color.alpha() > 0.0 && size.x > 0.0) else {
                *vis = Visibility::Hidden;
                return;
            };
            *vis = Visibility::Visible;
            sprite.color = color;
            sprite.custom_size = Some(Vec2::new(size.x, rows));
            // Corner in the texture, and texels in a pixel.
            sprite.rect = texels.map(|(corner, density)| {
                let min = corner + Vec2::new(0.0, cut) * density;
                Rect::from_corners(min, min + Vec2::new(size.x, rows) * density)
            });
            tf.translation = flx(at[0], at[1] + cut, z);
        };
        part(
            self.background,
            [x + self.slide[0], y + self.slide[1]],
            Vec2::new(CARD_W, CARD_H),
            Color::WHITE.with_alpha(highlight * shown),
            None,
            Z_LIST + z,
        );
        let icon_alpha = if problem { 0.5 } else { 1.0 };
        // Icons fill a square, whatever their shape: only the height can be cut.
        let density = self.icon_size.y / CARD_H;
        let icon_rect = Vec2::ZERO;
        part(
            self.icon,
            [x, y],
            Vec2::splat(CARD_H),
            Color::WHITE.with_alpha(icon_alpha * shown),
            Some((icon_rect, density)),
            Z_LIST + 0.1 + z,
        );
        let window = title_window(title_w, TEXT_W, self.selected_s);
        let title_color = if problem {
            PROBLEM_TITLE_COLOR
        } else {
            Color::WHITE
        };
        let title_x = x + TEXT_X + GUTTER;
        part(
            self.title,
            [title_x, y],
            Vec2::new((window.to - window.from).max(0.0), TITLE_H),
            title_color.with_alpha(shown),
            Some((cell + Vec2::new(GUTTER + window.from, 0.0), 1.0)),
            Z_LIST + 0.2 + z,
        );
        let description_color = if problem {
            PROBLEM_COLOR.with_alpha(shown)
        } else {
            Color::WHITE.with_alpha(0.7 * shown)
        };
        part(
            self.description,
            [x + TEXT_X, y + DESCRIPTION_Y],
            Vec2::new(TEXT_W, DESCRIPTION_H),
            description_color,
            Some((cell + Vec2::new(0.0, TITLE_H), 1.0)),
            Z_LIST + 0.2 + z,
        );
        // The icon of a wide or tall image: its whole width goes in the square.
        if let Ok((mut sprite, _, _)) = sprites.get_mut(self.icon)
            && let Some(rect) = &mut sprite.rect
        {
            rect.max.x = self.icon_size.x;
        }
    }
}
