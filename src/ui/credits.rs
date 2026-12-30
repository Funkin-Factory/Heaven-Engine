//! Credits screen (V-Slice `CreditsState`): the entries of the mods' scripts and the game's own
//! scroll up over black until the last one leaves.

use bevy::prelude::*;
use bevy::sprite::Anchor;

use crate::input::{Action, Controls};
use crate::mods::ModRegistry;
use crate::scripting::api::CreditsEntry;
use crate::utils::constants::{SCREEN_HEIGHT, SCREEN_WIDTH};

use super::freeplay_preview::FREEPLAY_RANDOM_MUSIC_PATH;
use super::genesis_style::flx;
use super::main_menu::{FREAKY_MENU_PATH, MainMenuState, MainMenuSubScreen, tick_main_menu_system};
use super::menu_scripts::MenuScriptLook;
use super::menu_shared::{ActiveScene, AppScene, MenuSharedState};
use super::quick_panel::QuickPanelState;
use super::text_outline::TextOutline;

const FONT_PATH: &str = "ui/fonts/Inconsolata Medium.ttf";
const HEADER_FONT_PATH: &str = "ui/fonts/Inconsolata Bold.ttf";
/// Advance of every Inconsolata glyph, as a part of the font size.
const GLYPH_ADVANCE: f32 = 0.5;
const SCREEN_PAD: f32 = 24.0;
const LINE_SIZE: f32 = 24.0;
const HEADER_SIZE: f32 = 32.0;
/// Space after an entry.
const ENTRY_GAP: f32 = LINE_SIZE * 2.5;
/// Lines take up the left half of the screen.
const LINE_WIDTH: f32 = (SCREEN_WIDTH - SCREEN_PAD * 2.0) * 0.5;
const SCROLL_PX_PER_S: f32 = 100.0;
const FAST_SCROLL_PX_PER_S: f32 = SCROLL_PX_PER_S * 4.0;
const MUSIC_FADE_S: f32 = 6.0;
/// Over the whole main menu.
const Z_CREDITS: f32 = 60.0;

/// The game's own entries, after those of the scripts.
const GAME_ENTRIES: [(&str, &str); 2] = [
    ("Friday Night Funkin'", "The Funkin' Crew Inc."),
    ("Heaven Engine", "Ported in Rust + Bevy"),
];

/// A line of the credits, already wrapped, at `y_px` from the top of the scroll.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CreditsLine {
    pub(crate) text: String,
    pub(crate) y_px: f32,
    pub(crate) height_px: f32,
    pub(crate) is_header: bool,
}

/// Breaks `text` between words so that no line is over `max_chars`; a longer word is cut.
fn wrap(text: &str, max_chars: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    let mut used = 0;
    for word in text.split(' ') {
        let len = word.chars().count();
        if used > 0 && used + 1 + len > max_chars {
            lines.push(String::new());
            used = 0;
        }
        for (i, letter) in word.chars().enumerate() {
            if i == 0 && used > 0 {
                if let Some(line) = lines.last_mut() {
                    line.push(' ');
                }
                used += 1;
            }
            if used >= max_chars {
                lines.push(String::new());
                used = 0;
            }
            if let Some(line) = lines.last_mut() {
                line.push(letter);
            }
            used += 1;
        }
    }
    lines
}

/// Places every line of `script_entries` and of the game's: a header takes its lines and one
/// more, and an entry leaves [`ENTRY_GAP`] after it.
pub(crate) fn layout_credits(script_entries: &[CreditsEntry]) -> Vec<CreditsLine> {
    let game = GAME_ENTRIES.map(|(header, line)| CreditsEntry {
        header: header.to_string(),
        lines: vec![line.to_string()],
    });
    let mut out = Vec::new();
    let mut y_px = 0.0;
    let mut place = |text: &str, is_header: bool, y_px: &mut f32| {
        let size = if is_header { HEADER_SIZE } else { LINE_SIZE };
        let max_chars = (LINE_WIDTH / (size * GLYPH_ADVANCE)) as usize;
        let wrapped = wrap(text, max_chars);
        let height_px = size * wrapped.len() as f32;
        out.push(CreditsLine {
            text: wrapped.join("\n"),
            y_px: *y_px,
            height_px,
            is_header,
        });
        *y_px += height_px;
    };
    for entry in script_entries.iter().chain(&game) {
        if !entry.header.is_empty() {
            place(&entry.header, true, &mut y_px);
            y_px += HEADER_SIZE;
        }
        for line in &entry.lines {
            place(line, false, &mut y_px);
        }
        y_px += ENTRY_GAP;
    }
    out
}

/// The scroll while the screen is open.
#[derive(Resource, Default)]
pub(crate) struct CreditsScreen {
    open: Option<Scroll>,
}

struct Scroll {
    lines: Vec<CreditsLine>,
    /// First line not on screen yet.
    next: usize,
    /// Top of the scroll in the screen.
    y_px: f32,
    fonts: [Handle<Font>; 2],
}

/// Everything of the screen; lines also keep their place in the scroll.
#[derive(Component)]
pub(crate) struct CreditsEntity;

#[derive(Component)]
pub(crate) struct CreditsLineSprite {
    y_px: f32,
    height_px: f32,
}

/// Scroll speed: faster with Enter or Space, stopped with Pause or Shift.
fn scroll_speed(keys: &ButtonInput<KeyCode>, controls: &Controls) -> f32 {
    if keys.any_pressed([KeyCode::Enter, KeyCode::Space]) {
        FAST_SCROLL_PX_PER_S
    } else if controls.pressed(keys, Action::Pause)
        || keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight])
    {
        0.0
    } else {
        SCROLL_PX_PER_S
    }
}

#[allow(clippy::too_many_arguments)] // Bevy system parameters.
pub(crate) fn tick_credits_system(
    time: Res<Time>,
    app_scene: Res<AppScene>,
    keys: Res<ButtonInput<KeyCode>>,
    controls: Res<Controls>,
    mods: Res<ModRegistry>,
    asset_server: Res<AssetServer>,
    look: Option<Res<MenuScriptLook>>,
    quick_panel: Option<Res<QuickPanelState>>,
    error_overlay: Option<Res<super::script_errors::ScriptErrorOverlay>>,
    mut commands: Commands,
    mut menu: ResMut<MainMenuState>,
    mut shared: ResMut<MenuSharedState>,
    mut credits: ResMut<CreditsScreen>,
    entities: Query<Entity, With<CreditsEntity>>,
    mut lines: Query<(Entity, &CreditsLineSprite, &mut Transform)>,
) {
    let wanted = app_scene.current == ActiveScene::MainMenu
        && menu.active
        && menu.sub_screen == MainMenuSubScreen::Credits;
    if !wanted {
        if credits.open.take().is_some() {
            for entity in &entities {
                commands.entity(entity).despawn();
            }
        }
        return;
    }
    let music = FREEPLAY_RANDOM_MUSIC_PATH;
    let Some(scroll) = &mut credits.open else {
        shared.ensure_menu_music(
            &mut commands,
            &mods,
            &asset_server,
            music,
            MUSIC_FADE_S,
            true,
        );
        commands.spawn((
            Sprite::from_color(Color::BLACK, Vec2::new(SCREEN_WIDTH, SCREEN_HEIGHT)),
            Transform::from_xyz(0.0, 0.0, Z_CREDITS),
            CreditsEntity,
        ));
        let font = |path: &str| {
            let served = mods.resolve_asset_server_path(path);
            asset_server.load(served.unwrap_or_else(|| path.to_string()))
        };
        let entries = look.as_deref().map_or(&[][..], |l| &l.credits_entries);
        credits.open = Some(Scroll {
            lines: layout_credits(entries),
            next: 0,
            y_px: SCREEN_HEIGHT,
            fonts: [font(FONT_PATH), font(HEADER_FONT_PATH)],
        });
        return;
    };

    scroll.y_px -= scroll_speed(&keys, &controls) * time.delta_secs().min(0.1);
    let mut on_screen = 0;
    for (entity, line, mut transform) in &mut lines {
        let top = scroll.y_px + line.y_px;
        if top + line.height_px <= 0.0 {
            commands.entity(entity).despawn();
            continue;
        }
        on_screen += 1;
        transform.translation = flx(SCREEN_PAD, top, Z_CREDITS + 1.0);
    }
    while let Some(line) = scroll.lines.get(scroll.next) {
        let top = scroll.y_px + line.y_px;
        if top >= SCREEN_HEIGHT {
            break;
        }
        let [font, header_font] = &scroll.fonts;
        let (font, size) = if line.is_header {
            (header_font, HEADER_SIZE)
        } else {
            (font, LINE_SIZE)
        };
        commands.spawn((
            Text2d::new(line.text.clone()),
            TextFont {
                font: font.clone().into(),
                font_size: FontSize::Px(size),
                ..default()
            },
            TextColor(Color::WHITE),
            TextOutline::black(1.0),
            Anchor::TOP_LEFT,
            Transform::from_translation(flx(SCREEN_PAD, top, Z_CREDITS + 1.0)),
            CreditsEntity,
            CreditsLineSprite {
                y_px: line.y_px,
                height_px: line.height_px,
            },
        ));
        on_screen += 1;
        scroll.next += 1;
    }

    let ended = on_screen == 0 && scroll.next >= scroll.lines.len();
    let blocked = quick_panel.is_some_and(|panel| panel.is_open())
        || look.is_some_and(|look| look.is_input_held());
    let back = !blocked
        && (controls.just_pressed(&keys, Action::Back)
            || keys.just_pressed(KeyCode::Escape)
            || (!super::script_errors::backspace_swallowed(error_overlay.as_deref())
                && keys.just_pressed(KeyCode::Backspace)));
    if ended || back {
        menu.sub_screen = MainMenuSubScreen::Root;
        let music = FREAKY_MENU_PATH;
        shared.ensure_menu_music(&mut commands, &mods, &asset_server, music, 0.0, true);
    }
}

pub(crate) struct CreditsPlugin;

impl Plugin for CreditsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<CreditsScreen>()
            .add_systems(Update, tick_credits_system.after(tick_main_menu_system));
    }
}
