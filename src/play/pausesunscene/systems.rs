use crate::core::audio::backend::prelude::*;
use std::time::Duration;

use crate::core::audio::backend::{
    AudioPlayer, AudioSink, AudioSinkPlayback, PlaybackMode, PlaybackSettings, Volume,
};
use bevy::app::AppExit;
use bevy::ecs::system::SystemParam;
use bevy::input::mouse::MouseWheel;
use bevy::prelude::*;
use bevy::sprite::Anchor;
use bevy::window::PrimaryWindow;

use crate::input::{Action, Controls, MouseWheelAccumulator};
use crate::mods::ModRegistry;
use crate::utils::alphabet::{
    AlphabetChar, AlphabetFontCache, AlphabetText, AtlasFont, set_alphabet_text_alpha,
    spawn_alphabet_text,
};
use crate::utils::constants::{FONT_VCR_OSD_MONO, SCREEN_HEIGHT, SCREEN_WIDTH};
use crate::utils::easing::EaseKind;

use super::super::plugin::PendingSongReload;
use super::super::scene::PlayState;
use super::super::song::list_song_difficulties_in;
use super::super::types::{PauseMode, PlayPhase};
use super::components::{
    BG_TARGET_ALPHA, BG_TWEEN_DURATION_S, CHARTER_FADE_DELAY_S, CHARTER_FADE_DURATION_S,
    CharterCyclePhase, MENU_BASE_X_FLX, MENU_NUDGE_X_FLX, MENU_SCROLL_SOUND_PATH,
    MENU_SCROLL_SOUND_VOLUME, MENU_SPACING_Y_FLX, MENU_STEP_X_FLX, MENU_TEXT_SCALE,
    MENU_TWEEN_DURATION_S, MENU_UNSELECTED_ALPHA, META_FONT_PX, META_LINE_PX,
    META_TWEEN_DURATION_S, MUSIC_FADE_IN_TIME_S, MUSIC_FINAL_VOLUME, MenuSlideDir,
    OFFSET_FAST_DELAY_S, OFFSET_FAST_RATE_MS_PER_S, OFFSET_MAX_MS, OFFSET_MIN_MS, PAUSE_BG_Z,
    PAUSE_CAMERA_ORDER, PAUSE_MENU_Z, PAUSE_META_Z, PauseBackgroundVisual, PauseMenuAction,
    PauseMenuEntryVisual, PauseMenuExitingEntry, PauseMetadataItem, PauseMusicAudio,
    PauseOverlayCamera, PauseSubSceneEntity, PauseSubSceneState, SUBMENU_SLIDE_DURATION_S,
    SUBMENU_SLIDE_OFFSET_X_FLX, pause_render_layer,
};

fn resolve_asset(mods: Option<&ModRegistry>, rel: &str) -> String {
    mods.and_then(|m| m.resolve_asset_server_path(rel))
        .unwrap_or_else(|| rel.to_string())
}

fn to_title_case(raw: &str) -> String {
    raw.split(['-', '_', ' '])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => {
                    let mut word = first.to_uppercase().to_string();
                    word.push_str(&chars.as_str().to_ascii_lowercase());
                    word
                }
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn extract_artist_and_charter(credits: &[String]) -> (String, String) {
    let mut artist: Option<String> = None;
    let mut charter: Option<String> = None;

    for line in credits {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("artist:") {
            artist = Some(trimmed.to_string());
        } else if lower.starts_with("charter:") {
            charter = Some(trimmed.to_string());
        } else if artist.is_none() && !trimmed.is_empty() {
            artist = Some(format!("Artist: {trimmed}"));
        }
    }

    (
        artist.unwrap_or_else(|| "Artist: Kawai Sprite".to_string()),
        charter.unwrap_or_else(|| "Charter: Unknown".to_string()),
    )
}

fn resolve_pause_music_asset(mods: Option<&ModRegistry>, state: &PlayState) -> String {
    let player_id = state
        .chart
        .characters
        .players
        .first()
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    // A script's suffix (`set_pause_music_suffix`, V-Slice `PauseSubState.musicSuffix`) wins.
    let suffix = if let Some(suffix) = state.pause_music_suffix.as_deref() {
        suffix
    } else if player_id.contains("pixel") {
        "-pixel"
    } else if player_id.starts_with("pico") {
        "-pico"
    } else {
        ""
    };

    if !suffix.is_empty() {
        let candidate = format!("ui/pause/music/breakfast{suffix}/breakfast{suffix}.ogg");
        if let Some(m) = mods
            && let Some(resolved) = m.resolve_asset_server_path(&candidate)
        {
            return resolved;
        }
    }
    resolve_asset(mods, "ui/pause/music/breakfast/breakfast.ogg")
}

#[inline]
fn flx_to_world(x_flx: f32, y_flx: f32, z: f32) -> Vec3 {
    Vec3::new(-SCREEN_WIDTH * 0.5 + x_flx, SCREEN_HEIGHT * 0.5 - y_flx, z)
}

/// Formats a pause menu item label, appending ` >` for submenu entries.
pub(crate) fn format_submenu_label(label: &str, is_submenu: bool) -> String {
    let trimmed = label.trim_end();
    if is_submenu && !trimmed.ends_with('>') {
        format!("{trimmed} >")
    } else {
        label.to_string()
    }
}

struct PauseMenuItemSpec {
    label: String,
    action: PauseMenuAction,
}

impl PauseMenuItemSpec {
    fn item(label: impl Into<String>, action: PauseMenuAction) -> Self {
        Self {
            label: label.into(),
            action,
        }
    }

    fn submenu(label: &str, target_mode: PauseMode) -> Self {
        Self {
            label: format_submenu_label(label, true),
            action: PauseMenuAction::OpenSubmenu(target_mode),
        }
    }
}

pub(crate) fn build_menu_entries(
    mode: PauseMode,
    state: &PlayState,
    is_replay: bool,
    mods: Option<&ModRegistry>,
) -> Vec<(String, PauseMenuAction)> {
    let specs: Vec<PauseMenuItemSpec> = match mode {
        PauseMode::Standard => {
            let mut entries = vec![
                PauseMenuItemSpec::item("Resume", PauseMenuAction::Resume),
                PauseMenuItemSpec::item("Restart Song", PauseMenuAction::RestartSong),
            ];
            if is_replay {
                entries.push(PauseMenuItemSpec::item(
                    "Restart Replay",
                    PauseMenuAction::RestartReplay,
                ));
            }
            entries.push(PauseMenuItemSpec::submenu(
                "Change Difficulty",
                PauseMode::Difficulty,
            ));
            if !state.is_practice_mode {
                entries.push(PauseMenuItemSpec::item(
                    "Enable Practice Mode",
                    PauseMenuAction::EnablePracticeMode,
                ));
            }
            entries.push(PauseMenuItemSpec::item(
                "Exit to Menu",
                PauseMenuAction::ExitToMenu,
            ));
            entries
        }
        PauseMode::Charting => vec![
            PauseMenuItemSpec::item("Resume", PauseMenuAction::Resume),
            PauseMenuItemSpec::item("Restart Song", PauseMenuAction::RestartSong),
            PauseMenuItemSpec::item(
                "Return to Chart Editor",
                PauseMenuAction::ReturnToChartEditor,
            ),
        ],
        PauseMode::Difficulty => {
            let mut entries = Vec::new();
            if let Some(m) = mods {
                for diff in
                    list_song_difficulties_in(m, &state.chart.song_id, &state.current_difficulty)
                {
                    entries.push(PauseMenuItemSpec::item(
                        to_title_case(&diff),
                        PauseMenuAction::ChangeDifficulty(diff),
                    ));
                }
            }
            entries.push(PauseMenuItemSpec::item(
                "Back",
                PauseMenuAction::BackSubmenu,
            ));
            entries
        }
        PauseMode::Conversation => vec![
            PauseMenuItemSpec::item("Resume", PauseMenuAction::Resume),
            PauseMenuItemSpec::item("Skip Dialogue", PauseMenuAction::SkipConversation),
            PauseMenuItemSpec::item("Restart Dialogue", PauseMenuAction::RestartConversation),
            PauseMenuItemSpec::item("Exit to Menu", PauseMenuAction::ExitToMenu),
        ],
        PauseMode::Cutscene => vec![
            PauseMenuItemSpec::item("Resume", PauseMenuAction::Resume),
            PauseMenuItemSpec::item("Skip Cutscene", PauseMenuAction::SkipCutscene),
            PauseMenuItemSpec::item("Restart Cutscene", PauseMenuAction::RestartCutscene),
            PauseMenuItemSpec::item("Exit to Menu", PauseMenuAction::ExitToMenu),
        ],
    };
    specs
        .into_iter()
        .map(|spec| (spec.label, spec.action))
        .collect()
}

/// Genesis Engine layout: the selected entry on the vertical centre, the others stepping left
/// as they get further away. Alphabet text is placed by its top-left corner, so the row is
/// shifted up by half its height.
pub(crate) fn menu_target_coords(entry_index: usize, current_entry: usize) -> (f32, f32) {
    let diff = (entry_index as f32) - (current_entry as f32);
    let target_x = MENU_BASE_X_FLX - diff.abs() * MENU_STEP_X_FLX;
    let target_y = SCREEN_HEIGHT * 0.5 + diff * MENU_SPACING_Y_FLX - 35.0 * MENU_TEXT_SCALE;
    (target_x, target_y)
}

/// `m:ss` of a song position in milliseconds.
pub(crate) fn format_song_time(ms: f64) -> String {
    let total_s = (ms.max(0.0) / 1000.0).floor() as u64;
    format!("{}:{:02}", total_s / 60, total_s % 60)
}

/// One metadata line of the pause screen.
struct MetaSpec {
    text: String,
    y_flx: f32,
    px: f32,
    practice: bool,
    artist: bool,
    deaths: bool,
    offset: bool,
    /// Bottom-left hint instead of the right-aligned column.
    left: bool,
}

impl MetaSpec {
    fn right(text: String, y_flx: f32) -> Self {
        Self {
            text,
            y_flx,
            px: META_FONT_PX,
            practice: false,
            artist: false,
            deaths: false,
            offset: false,
            left: false,
        }
    }
}

fn spawn_pause_menu_entries(
    commands: &mut Commands,
    pause: &mut PauseSubSceneState,
    state: &PlayState,
    mods: Option<&ModRegistry>,
    asset_server: &AssetServer,
    layouts: &mut Assets<TextureAtlasLayout>,
    font_cache: &mut AlphabetFontCache,
    slide_dir: MenuSlideDir,
) {
    let entries = build_menu_entries(pause.mode, state, pause.is_replay, mods);
    pause.entry_count = entries.len();
    pause.current_entry = pause
        .pending_initial_entry
        .min(pause.entry_count.saturating_sub(1));
    pause.pending_initial_entry = 0;

    let Some(font_data) = font_cache.get_or_load(AtlasFont::Bold, mods, asset_server, layouts)
    else {
        return;
    };
    let layer = pause_render_layer();
    let enter_offset_x = match slide_dir {
        MenuSlideDir::None => 0.0,
        MenuSlideDir::RightToLeft => SUBMENU_SLIDE_OFFSET_X_FLX,
        MenuSlideDir::LeftToRight => -SUBMENU_SLIDE_OFFSET_X_FLX,
    };
    let (tween_elapsed_s, tween_duration_s) = match slide_dir {
        MenuSlideDir::None => (MENU_TWEEN_DURATION_S, MENU_TWEEN_DURATION_S),
        MenuSlideDir::RightToLeft | MenuSlideDir::LeftToRight => (0.0, SUBMENU_SLIDE_DURATION_S),
    };

    for (idx, (label, action)) in entries.into_iter().enumerate() {
        let (target_x, target_y) = menu_target_coords(idx, pause.current_entry);
        let initial_x = target_x + enter_offset_x;
        let initial_y = target_y;
        let alpha = if idx == pause.current_entry {
            1.0
        } else {
            MENU_UNSELECTED_ALPHA
        };

        let ent = spawn_alphabet_text(
            commands,
            AtlasFont::Bold,
            font_data,
            &label.to_uppercase(),
            flx_to_world(initial_x, initial_y, PAUSE_MENU_Z),
            MENU_TEXT_SCALE,
            alpha,
            Some(layer.clone()),
        );
        commands.entity(ent).insert((
            PauseSubSceneEntity,
            PauseMenuEntryVisual {
                index: idx,
                action,
                start_x_flx: initial_x,
                start_y_flx: initial_y,
                target_x_flx: target_x,
                target_y_flx: target_y,
                current_x_flx: initial_x,
                current_y_flx: initial_y,
                tween_elapsed_s,
                tween_duration_s,
                alpha,
                last_alpha: alpha,
                nudge_back: false,
            },
        ));
    }
}

fn deaths_label(mode: PauseMode, death_counter: u32) -> String {
    match mode {
        PauseMode::Standard | PauseMode::Difficulty => format!("{death_counter} Blue Balls"),
        PauseMode::Charting => "Chart Editor Preview".to_string(),
        PauseMode::Conversation => "Dialogue Paused".to_string(),
        PauseMode::Cutscene => "Video Paused".to_string(),
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn sync_pause_subscene(
    mut commands: Commands,
    app_scene: Option<Res<crate::ui::AppScene>>,
    state: Res<PlayState>,
    mods: Option<Res<ModRegistry>>,
    replay_player: Option<Res<crate::play::replay::ReplayPlayer>>,
    asset_server: Res<AssetServer>,
    mut layouts: ResMut<Assets<TextureAtlasLayout>>,
    mut font_cache: ResMut<AlphabetFontCache>,
    mut pause: ResMut<PauseSubSceneState>,
    entities: Query<Entity, With<PauseSubSceneEntity>>,
    mut pause_cameras: Query<(Entity, &mut Camera), With<PauseOverlayCamera>>,
    menu_entries: Query<(Entity, &PauseMenuEntryVisual)>,
    exiting_entries: Query<Entity, With<PauseMenuExitingEntry>>,
    mut meta_texts: Query<(&PauseMetadataItem, &mut Text2d, &mut Visibility)>,
) {
    let in_play = app_scene
        .as_deref()
        .is_none_or(|s| s.current == crate::ui::ActiveScene::Play);

    let PlayPhase::Paused(requested_mode) = state.phase else {
        if pause.active {
            for ent in &entities {
                commands.entity(ent).despawn();
            }
            for (_, mut cam) in &mut pause_cameras {
                cam.is_active = false;
            }
            *pause = PauseSubSceneState::default();
            let _ = crate::ui::menu_shared::trim_process_heap();
        }
        if !in_play {
            for (ent, _) in &pause_cameras {
                commands.entity(ent).despawn();
            }
        }
        return;
    };

    let mods_ref = mods.as_deref();
    let is_replay = replay_player
        .as_deref()
        .is_some_and(crate::play::replay::ReplayPlayer::is_active);

    if !pause.active {
        let (artist_label, charter_label) = extract_artist_and_charter(&state.chart.credits);
        let scroll_sfx = Some(asset_server.load(resolve_asset(mods_ref, MENU_SCROLL_SOUND_PATH)));
        *pause = PauseSubSceneState {
            active: true,
            mode: requested_mode,
            submenu_stack: Vec::new(),
            current_entry: 0,
            entry_count: 0,
            pending_initial_entry: 0,
            pending_transition: MenuSlideDir::None,
            just_opened: true,
            allow_input: true,
            debug_hidden: false,
            bg_elapsed_s: 0.0,
            bg_settled: false,
            charter_phase: CharterCyclePhase::WaitingToFadeOut,
            // Only cycle artist/charter when the chart names a charter.
            charter_timer_s: if charter_label == "Charter: Unknown" {
                f32::INFINITY
            } else {
                CHARTER_FADE_DELAY_S
            },
            showing_charter: false,
            artist_label: artist_label.clone(),
            charter_label,
            fast_offset: false,
            last_offset_press_s: 0.0,
            needs_menu_rebuild: false,
            music_was_focused: true,
            is_replay,
            scroll_sfx,
        };

        let layer = pause_render_layer();

        if let Some((_, mut cam)) = pause_cameras.iter_mut().next() {
            cam.is_active = true;
        } else {
            commands.spawn((
                Camera2d,
                Camera {
                    order: PAUSE_CAMERA_ORDER,
                    clear_color: ClearColorConfig::None,
                    ..default()
                },
                Msaa::Off,
                layer.clone(),
                PauseOverlayCamera,
            ));
        }

        commands.spawn((
            Sprite::from_color(
                Color::srgba(0.0, 0.0, 0.0, 0.0),
                Vec2::new(SCREEN_WIDTH * 4.0, SCREEN_HEIGHT * 4.0),
            ),
            Transform::from_xyz(0.0, 0.0, PAUSE_BG_Z),
            layer.clone(),
            PauseBackgroundVisual,
            PauseSubSceneEntity,
        ));

        let music_path = resolve_pause_music_asset(mods_ref, &state);
        // `LoopingAudio` + `Once` instead of `Loop`, which would buffer the decoded track.
        let music_handle: Handle<crate::core::audio::LoopingAudio> = asset_server.load(music_path);
        commands.spawn((
            AudioPlayer(music_handle),
            PlaybackSettings {
                mode: PlaybackMode::Once,
                volume: Volume::Linear(0.0),
                ..default()
            },
            crate::core::audio::backend::AudioRoute::MUSIC,
            PauseMusicAudio {
                fade_elapsed_s: 0.0,
                random_seek_done: false,
            },
            crate::ui::soundtray::SelfManagedVolume,
            PauseSubSceneEntity,
        ));

        let font_handle: Handle<Font> =
            asset_server.load(resolve_asset(mods_ref, FONT_VCR_OSD_MONO));
        let right_x = SCREEN_WIDTH * 0.5 - 15.0;
        let left_x = -SCREEN_WIDTH * 0.5 + 15.0;

        // Genesis Engine layout: song, credit and difficulty in upper case at the top right,
        // `[elapsed / length]` at the bottom right once the song has started.
        let time_label = if state.conductor.song_position_ms > 0.0 {
            format!(
                "[{} / {}]",
                format_song_time(state.conductor.song_position_ms),
                format_song_time(state.chart.length_ms)
            )
        } else {
            String::new()
        };
        let top = 15.0;
        // Script credit lines (`add_pause_credit`) go under the artist and push the rest down.
        let credits = state.pause_credits.len() as f32;
        let below = top + META_LINE_PX * credits;
        let credit_specs = state.pause_credits.iter().enumerate().map(|(i, line)| {
            MetaSpec::right(line.to_uppercase(), top + META_LINE_PX * (2.0 + i as f32))
        });
        let meta_specs = [
            MetaSpec::right(state.chart.song_name.to_uppercase(), top),
            MetaSpec {
                artist: true,
                ..MetaSpec::right(artist_label, top + META_LINE_PX)
            },
            MetaSpec::right(
                state.current_difficulty.to_uppercase(),
                below + META_LINE_PX * 2.0,
            ),
            MetaSpec {
                deaths: true,
                ..MetaSpec::right(
                    deaths_label(pause.mode, state.death_counter).to_uppercase(),
                    below + META_LINE_PX * 3.0,
                )
            },
            MetaSpec {
                practice: true,
                ..MetaSpec::right("PRACTICE MODE".to_string(), below + META_LINE_PX * 4.0)
            },
            MetaSpec::right(time_label, SCREEN_HEIGHT - 15.0 - META_FONT_PX),
            MetaSpec {
                px: 16.0,
                offset: true,
                left: true,
                ..MetaSpec::right(
                    format!(
                        "Global Offset: {}ms",
                        state.conductor.global_offset_ms.round() as i32
                    ),
                    SCREEN_HEIGHT - 72.0,
                )
            },
            MetaSpec {
                px: 16.0,
                left: true,
                ..MetaSpec::right(
                    "Hold SHIFT-UP/DOWN,\nto change the offset.".to_string(),
                    SCREEN_HEIGHT - 52.0,
                )
            },
        ];

        for spec in meta_specs.into_iter().chain(credit_specs) {
            let vis = if spec.practice && !state.is_practice_mode {
                Visibility::Hidden
            } else {
                Visibility::Visible
            };
            let (x, anchor, justify) = if spec.left {
                (left_x, Anchor::TOP_LEFT, Justify::Left)
            } else {
                (right_x, Anchor::TOP_RIGHT, Justify::Right)
            };
            commands.spawn((
                Text2d::new(spec.text),
                TextFont {
                    font: font_handle.clone().into(),
                    font_size: FontSize::Px(spec.px),
                    ..default()
                },
                TextColor(Color::srgba(1.0, 1.0, 1.0, 0.0)),
                TextLayout::justify(justify),
                anchor,
                Transform::from_xyz(x, SCREEN_HEIGHT * 0.5 - spec.y_flx, PAUSE_META_Z),
                vis,
                layer.clone(),
                PauseMetadataItem {
                    start_y_flx: spec.y_flx,
                    target_y_flx: spec.y_flx,
                    delay_s: 0.0,
                    elapsed_s: 0.0,
                    settled: false,
                    is_practice_only: spec.practice,
                    is_artist_slot: spec.artist,
                    is_deaths_slot: spec.deaths,
                    is_offset_slot: spec.offset,
                },
                PauseSubSceneEntity,
            ));
        }

        spawn_pause_menu_entries(
            &mut commands,
            &mut pause,
            &state,
            mods_ref,
            &asset_server,
            &mut layouts,
            &mut font_cache,
            MenuSlideDir::None,
        );
        return;
    }

    if pause.is_replay != is_replay {
        pause.is_replay = is_replay;
        pause.needs_menu_rebuild = true;
    }

    if pause.needs_menu_rebuild {
        pause.needs_menu_rebuild = false;
        let slide_dir = std::mem::take(&mut pause.pending_transition);
        for ent in &exiting_entries {
            commands.entity(ent).despawn();
        }
        let exit_offset = match slide_dir {
            MenuSlideDir::None => None,
            MenuSlideDir::RightToLeft => Some(-SUBMENU_SLIDE_OFFSET_X_FLX),
            MenuSlideDir::LeftToRight => Some(SUBMENU_SLIDE_OFFSET_X_FLX),
        };
        for (ent, entry) in &menu_entries {
            if let Some(dx) = exit_offset {
                commands
                    .entity(ent)
                    .remove::<PauseMenuEntryVisual>()
                    .insert(PauseMenuExitingEntry {
                        start_x_flx: entry.current_x_flx,
                        target_x_flx: entry.current_x_flx + dx,
                        y_flx: entry.current_y_flx,
                        elapsed_s: 0.0,
                        duration_s: SUBMENU_SLIDE_DURATION_S,
                        start_alpha: entry.alpha,
                    });
            } else {
                commands.entity(ent).despawn();
            }
        }
        for (meta, mut txt, mut vis) in &mut meta_texts {
            if meta.is_practice_only {
                let target = if state.is_practice_mode && !pause.debug_hidden {
                    Visibility::Visible
                } else {
                    Visibility::Hidden
                };
                if *vis != target {
                    *vis = target;
                }
            }
            if meta.is_deaths_slot {
                **txt = deaths_label(pause.mode, state.death_counter).to_uppercase();
            }
        }
        spawn_pause_menu_entries(
            &mut commands,
            &mut pause,
            &state,
            mods_ref,
            &asset_server,
            &mut layouts,
            &mut font_cache,
            slide_dir,
        );
    }
}

fn spawn_pause_scroll_sfx(commands: &mut Commands, pause: &PauseSubSceneState) {
    let Some(scroll_handle) = pause.scroll_sfx.clone() else {
        return;
    };
    commands.spawn((
        AudioPlayer(scroll_handle),
        PlaybackSettings {
            mode: PlaybackMode::Despawn,
            volume: Volume::Linear(MENU_SCROLL_SOUND_VOLUME),
            ..default()
        },
        crate::core::audio::backend::AudioRoute::UI,
    ));
}

#[derive(SystemParam)]
pub(super) struct PauseInputControls<'w, 's> {
    keys: Res<'w, ButtonInput<KeyCode>>,
    controls: Res<'w, Controls>,
    wheel: MessageReader<'w, 's, MouseWheel>,
    wheel_acc: Local<'s, MouseWheelAccumulator>,
    error_overlay: Option<Res<'w, crate::ui::script_errors::ScriptErrorOverlay>>,
}

#[derive(SystemParam)]
pub(super) struct PauseInputTargets<'w> {
    replay_player: Option<ResMut<'w, crate::play::replay::ReplayPlayer>>,
    pending_reload: ResMut<'w, PendingSongReload>,
    dialogue: ResMut<'w, crate::play::cutscene::DialogueRuntime>,
    video: ResMut<'w, crate::play::cutscene::VideoCutsceneState>,
    app_scene: ResMut<'w, crate::ui::AppScene>,
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(super) fn handle_pause_input(
    mut commands: Commands,
    time: Res<Time>,
    mut input: PauseInputControls,
    mut state: ResMut<PlayState>,
    mut pause: ResMut<PauseSubSceneState>,
    mut targets: PauseInputTargets,
    mut exit: MessageWriter<AppExit>,
    mut menu_entries: Query<&mut PauseMenuEntryVisual>,
    mut meta_items: Query<
        (&PauseMetadataItem, &mut Text2d, &mut Visibility),
        Without<PauseBackgroundVisual>,
    >,
    mut bg_query: Query<&mut Visibility, With<PauseBackgroundVisual>>,
) {
    if !pause.active || !matches!(state.phase, PlayPhase::Paused(_)) || !pause.allow_input {
        input.wheel.clear();
        input.wheel_acc.reset();
        return;
    }

    // Offset modification (Hold SHIFT + UP/DOWN) matching PauseSubState.hx.
    let shift_held =
        input.keys.pressed(KeyCode::ShiftLeft) || input.keys.pressed(KeyCode::ShiftRight);
    let up_held = input.controls.pressed(&input.keys, Action::UiUp);
    let down_held = input.controls.pressed(&input.keys, Action::UiDown);
    if shift_held && (up_held || down_held) {
        input.wheel.clear();
        input.wheel_acc.reset();
        let up_just = input.controls.just_pressed(&input.keys, Action::UiUp);
        let down_just = input.controls.just_pressed(&input.keys, Action::UiDown);
        pause.last_offset_press_s += time.delta_secs();

        let mut offset = state.conductor.global_offset_ms;
        if !pause.fast_offset {
            if pause.last_offset_press_s > OFFSET_FAST_DELAY_S {
                pause.fast_offset = true;
                pause.last_offset_press_s = 0.0;
            }
            if up_just || down_just {
                offset += if up_just || up_held { 1.0 } else { -1.0 };
            }
        } else {
            let dir = if up_just || up_held { 1.0 } else { -1.0 };
            offset += dir * (f64::from(time.delta_secs()) * OFFSET_FAST_RATE_MS_PER_S);
        }
        offset = offset.clamp(OFFSET_MIN_MS, OFFSET_MAX_MS);
        state.conductor.global_offset_ms = offset;

        for (meta, mut txt, _) in &mut meta_items {
            if meta.is_offset_slot {
                **txt = format!("Global Offset: {}ms", offset.round() as i32);
            }
        }
        return;
    } else {
        pause.fast_offset = false;
        pause.last_offset_press_s = 0.0;
    }

    // H key toggles pause overlay visibility for clean screenshots (PauseSubState.hx:870).
    if input.keys.just_pressed(KeyCode::KeyH) {
        pause.debug_hidden = !pause.debug_hidden;
        let vis = if pause.debug_hidden {
            Visibility::Hidden
        } else {
            Visibility::Visible
        };
        for mut bg_vis in &mut bg_query {
            *bg_vis = vis;
        }
        for (meta, _, mut m_vis) in &mut meta_items {
            if meta.is_practice_only && !state.is_practice_mode {
                *m_vis = Visibility::Hidden;
            } else {
                *m_vis = vis;
            }
        }
    }

    // Ignore Accept/Pause/Scroll on the first frame so opening the pause menu doesn't skip or close it.
    if pause.just_opened {
        pause.just_opened = false;
        input.wheel.clear();
        input.wheel_acc.reset();
        return;
    }

    let mut selection_delta = input.wheel_acc.drain_steps(&mut input.wheel);
    if input.controls.just_pressed(&input.keys, Action::UiUp) {
        selection_delta -= 1;
    }
    if input.controls.just_pressed(&input.keys, Action::UiDown) {
        selection_delta += 1;
    }

    if selection_delta != 0 && pause.entry_count > 0 {
        let len = pause.entry_count as isize;
        let prev = pause.current_entry;
        pause.current_entry =
            ((pause.current_entry as isize + selection_delta).rem_euclid(len)) as usize;

        if pause.current_entry != prev {
            spawn_pause_scroll_sfx(&mut commands, &pause);

            for mut entry in &mut menu_entries {
                let is_selected = entry.index == pause.current_entry;
                entry.alpha = if is_selected {
                    1.0
                } else {
                    MENU_UNSELECTED_ALPHA
                };
                entry.start_x_flx = entry.current_x_flx;
                entry.start_y_flx = entry.current_y_flx;
                let (tx, ty) = menu_target_coords(entry.index, pause.current_entry);
                entry.target_x_flx = if is_selected {
                    tx + MENU_NUDGE_X_FLX
                } else {
                    tx
                };
                entry.target_y_flx = ty;
                entry.nudge_back = is_selected;
                entry.tween_elapsed_s = 0.0;
                entry.tween_duration_s = MENU_TWEEN_DURATION_S;
            }
        }
    }

    let accept_hit = input.controls.just_pressed(&input.keys, Action::Accept)
        || input
            .keys
            .any_just_pressed([KeyCode::Enter, KeyCode::NumpadEnter]);
    let back_hit = !crate::ui::script_errors::backspace_swallowed(input.error_overlay.as_deref())
        && (input.controls.just_pressed(&input.keys, Action::Back)
            || input
                .keys
                .any_just_pressed([KeyCode::Escape, KeyCode::Backspace]));

    if accept_hit && pause.entry_count > 0 {
        let selected_action = menu_entries
            .iter()
            .find(|e| e.index == pause.current_entry)
            .map(|e| e.action.clone());

        if let Some(action) = selected_action {
            match action {
                PauseMenuAction::Resume => {
                    state.resume();
                }
                PauseMenuAction::SkipCutscene => {
                    if state.cutscenes.is_playing() {
                        state.request_cutscene_skip();
                    } else {
                        targets.video.queue_skip();
                    }
                    state.resume();
                }
                PauseMenuAction::SkipConversation => {
                    targets.dialogue.queue_skip();
                    state.resume();
                }
                PauseMenuAction::RestartCutscene => {
                    if state.cutscenes.is_playing() {
                        state.cutscenes.request_restart();
                    } else {
                        targets.video.queue_restart();
                    }
                    state.resume();
                }
                PauseMenuAction::RestartConversation => {
                    targets.dialogue.queue_restart();
                    state.resume();
                }
                PauseMenuAction::RestartSong => {
                    if let Some(ref mut rp) = targets.replay_player
                        && rp.is_active()
                    {
                        rp.stop();
                        state.replay_label = None;
                        state.playback_rate = 1.0;
                        state.player_strumline.is_downscroll = targets.app_scene.options.downscroll;
                        state.opponent_strumline.is_downscroll =
                            targets.app_scene.options.downscroll;
                        state.set_middlescroll_default(targets.app_scene.options.middlescroll);
                        state.player_strumline.ghost_tap_enabled =
                            targets.app_scene.options.ghost_tap;
                        state.lazer_scoring = targets.app_scene.options.lazer_scoring;
                        state.conductor.global_offset_ms =
                            f64::from(targets.app_scene.options.global_offset);
                    }
                    state.needs_reset = true;
                    state.resume();
                }
                PauseMenuAction::RestartReplay => {
                    state.needs_reset = true;
                    state.resume();
                }
                PauseMenuAction::OpenSubmenu(target_mode) => {
                    pause.enter_submenu(target_mode);
                    spawn_pause_scroll_sfx(&mut commands, &pause);
                }
                PauseMenuAction::BackSubmenu => {
                    if pause.exit_submenu() {
                        spawn_pause_scroll_sfx(&mut commands, &pause);
                    }
                }
                PauseMenuAction::ChangeDifficulty(diff) => {
                    targets.pending_reload.request =
                        Some((state.chart.song_id.clone(), Some(diff), None));
                    state.resume();
                }
                PauseMenuAction::EnablePracticeMode => {
                    state.is_practice_mode = true;
                    pause.pending_initial_entry = pause.current_entry;
                    pause.pending_transition = MenuSlideDir::None;
                    pause.needs_menu_rebuild = true;
                }
                PauseMenuAction::ExitToMenu | PauseMenuAction::ReturnToChartEditor => {
                    pause.allow_input = false;
                    if targets.app_scene.started_from_cli {
                        exit.write(AppExit::Success);
                    } else {
                        // The song stays paused while the stickers cover it.
                        targets.app_scene.exit_to_menu_requested = true;
                    }
                }
            }
        }
    } else if back_hit && pause.exit_submenu() {
        spawn_pause_scroll_sfx(&mut commands, &pause);
    } else if input.controls.just_pressed(&input.keys, Action::Pause) || back_hit {
        state.resume();
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(super) fn animate_pause_subscene(
    mut commands: Commands,
    time: Res<Time>,
    windows: Query<&Window, With<PrimaryWindow>>,
    audio_sources: Res<Assets<crate::core::audio::LoopingAudio>>,
    mut pause: ResMut<PauseSubSceneState>,
    mut bg_query: Query<&mut Sprite, With<PauseBackgroundVisual>>,
    mut meta_query: Query<
        (
            &mut PauseMetadataItem,
            &mut Text2d,
            &mut TextColor,
            &mut Transform,
        ),
        Without<PauseBackgroundVisual>,
    >,
    mut menu_query: Query<
        (
            Entity,
            &mut PauseMenuEntryVisual,
            &mut Transform,
            &mut Visibility,
        ),
        (
            Without<PauseBackgroundVisual>,
            Without<PauseMetadataItem>,
            Without<PauseMenuExitingEntry>,
        ),
    >,
    mut exiting_query: Query<
        (
            Entity,
            &mut PauseMenuExitingEntry,
            &mut Transform,
            &mut Visibility,
        ),
        (
            Without<PauseBackgroundVisual>,
            Without<PauseMetadataItem>,
            Without<PauseMenuEntryVisual>,
        ),
    >,
    mut alpha_texts: Query<&mut AlphabetText>,
    mut alpha_chars: Query<&mut Sprite, (With<AlphabetChar>, Without<PauseBackgroundVisual>)>,
    mut music_query: Query<(
        &AudioPlayer<crate::core::audio::LoopingAudio>,
        &mut PauseMusicAudio,
        &mut AudioSink,
    )>,
    preferences: Option<Res<crate::core::preferences::UserPreferences>>,
) {
    if !pause.active {
        return;
    }

    let dt = time.delta_secs();
    // The music stops with the window's focus only under "Pause on Unfocus".
    let auto_pause = preferences
        .as_deref()
        .is_some_and(|p| p.snapshot().auto_pause);

    // Background alpha fade-in (0.0 -> 0.75 over 0.25s quartOut).
    if !pause.bg_settled {
        pause.bg_elapsed_s = (pause.bg_elapsed_s + dt).min(BG_TWEEN_DURATION_S);
        let bg_t =
            EaseKind::QuartOut.eval(f64::from(pause.bg_elapsed_s / BG_TWEEN_DURATION_S)) as f32;
        let bg_alpha = BG_TARGET_ALPHA * bg_t;
        for mut sprite in &mut bg_query {
            sprite.color = Color::srgba(0.0, 0.0, 0.0, bg_alpha);
        }
        if pause.bg_elapsed_s >= BG_TWEEN_DURATION_S {
            pause.bg_settled = true;
        }
    }

    // Artist <-> Charter cycling timer (skip when charter is unknown).
    let mut artist_cycle_alpha = 1.0_f32;
    let mut swap_artist_text = false;
    let cycle_active = pause.charter_timer_s.is_finite();
    if cycle_active {
        match pause.charter_phase {
            CharterCyclePhase::WaitingToFadeOut => {
                pause.charter_timer_s -= dt;
                if pause.charter_timer_s <= 0.0 {
                    pause.charter_phase = CharterCyclePhase::FadingOut;
                    pause.charter_timer_s = 0.0;
                }
            }
            CharterCyclePhase::FadingOut => {
                pause.charter_timer_s += dt;
                let u = (pause.charter_timer_s / CHARTER_FADE_DURATION_S).clamp(0.0, 1.0);
                artist_cycle_alpha = 1.0 - EaseKind::QuartOut.eval(f64::from(u)) as f32;
                if u >= 1.0 {
                    pause.showing_charter = !pause.showing_charter;
                    swap_artist_text = true;
                    pause.charter_phase = CharterCyclePhase::FadingIn;
                    pause.charter_timer_s = 0.0;
                }
            }
            CharterCyclePhase::FadingIn => {
                pause.charter_timer_s += dt;
                let u = (pause.charter_timer_s / CHARTER_FADE_DURATION_S).clamp(0.0, 1.0);
                artist_cycle_alpha = EaseKind::QuartOut.eval(f64::from(u)) as f32;
                if u >= 1.0 {
                    pause.charter_phase = CharterCyclePhase::WaitingToFadeOut;
                    pause.charter_timer_s = CHARTER_FADE_DELAY_S;
                }
            }
        }
    }

    // Staggered metadata fade-in & drop-in; settled non-artist slots skip per-frame mutations.
    let cycling_artist_alpha =
        cycle_active && pause.charter_phase != CharterCyclePhase::WaitingToFadeOut;
    for (mut meta, mut text, mut color, mut tf) in &mut meta_query {
        if !meta.settled {
            meta.elapsed_s += dt;
            let active_t =
                ((meta.elapsed_s - meta.delay_s) / META_TWEEN_DURATION_S).clamp(0.0, 1.0);
            let eased = EaseKind::QuartOut.eval(f64::from(active_t)) as f32;
            let y_flx = meta.start_y_flx + (meta.target_y_flx - meta.start_y_flx) * eased;
            tf.translation.y = SCREEN_HEIGHT * 0.5 - y_flx;

            let mut alpha = eased;
            if meta.is_artist_slot {
                if swap_artist_text {
                    **text = if pause.showing_charter {
                        pause.charter_label.clone()
                    } else {
                        pause.artist_label.clone()
                    };
                }
                if active_t >= 1.0 {
                    alpha *= artist_cycle_alpha;
                }
            }
            color.0 = Color::srgba(1.0, 1.0, 1.0, alpha);
            if active_t >= 1.0 {
                meta.settled = true;
            }
        } else if meta.is_artist_slot && (cycling_artist_alpha || swap_artist_text) {
            if swap_artist_text {
                **text = if pause.showing_charter {
                    pause.charter_label.clone()
                } else {
                    pause.artist_label.clone()
                };
            }
            color.0 = Color::srgba(1.0, 1.0, 1.0, artist_cycle_alpha);
        }
    }

    // Menu entry position tweens & alpha (only mutate alphabet sprites when alpha changes).
    let menu_vis = if pause.debug_hidden {
        Visibility::Hidden
    } else {
        Visibility::Visible
    };
    for (ent, mut entry, mut tf, mut vis) in &mut menu_query {
        if *vis != menu_vis {
            *vis = menu_vis;
        }
        let duration = entry.tween_duration_s.max(1e-4);
        if entry.tween_elapsed_s >= duration && entry.nudge_back {
            // Second half of the selection pop: ease back onto the target.
            entry.nudge_back = false;
            entry.start_x_flx = entry.current_x_flx;
            entry.start_y_flx = entry.current_y_flx;
            entry.target_x_flx -= MENU_NUDGE_X_FLX;
            entry.tween_elapsed_s = 0.0;
            entry.tween_duration_s = MENU_TWEEN_DURATION_S;
        }
        let duration = entry.tween_duration_s.max(1e-4);
        if entry.tween_elapsed_s < duration {
            entry.tween_elapsed_s = (entry.tween_elapsed_s + dt).min(duration);
            let t = (entry.tween_elapsed_s / duration).clamp(0.0, 1.0);
            let ease_kind = if duration > MENU_TWEEN_DURATION_S + 1e-4 {
                EaseKind::QuartOut
            } else {
                EaseKind::CubeOut
            };
            let eased = ease_kind.eval(f64::from(t)) as f32;
            entry.current_x_flx =
                entry.start_x_flx + (entry.target_x_flx - entry.start_x_flx) * eased;
            entry.current_y_flx =
                entry.start_y_flx + (entry.target_y_flx - entry.start_y_flx) * eased;
            tf.translation = flx_to_world(entry.current_x_flx, entry.current_y_flx, PAUSE_MENU_Z);
        }
        if (entry.alpha - entry.last_alpha).abs() > 1e-4 {
            entry.last_alpha = entry.alpha;
            set_alphabet_text_alpha(ent, entry.alpha, &mut alpha_texts, &mut alpha_chars);
        }
    }

    // Slide-out and despawn outgoing submenu entries.
    for (ent, mut exiting, mut tf, mut vis) in &mut exiting_query {
        if *vis != menu_vis {
            *vis = menu_vis;
        }
        exiting.elapsed_s = (exiting.elapsed_s + dt).min(exiting.duration_s);
        let t = (exiting.elapsed_s / exiting.duration_s.max(1e-4)).clamp(0.0, 1.0);
        let eased = EaseKind::QuartOut.eval(f64::from(t)) as f32;
        let x = exiting.start_x_flx + (exiting.target_x_flx - exiting.start_x_flx) * eased;
        tf.translation = flx_to_world(x, exiting.y_flx, PAUSE_MENU_Z - 1.0);
        let alpha = exiting.start_alpha * (1.0 - eased);
        set_alphabet_text_alpha(ent, alpha, &mut alpha_texts, &mut alpha_chars);
        if exiting.elapsed_s >= exiting.duration_s {
            commands.entity(ent).despawn();
        }
    }

    // Pause music fade-in, initial random seek, and focus pause/resume.
    let is_focused = windows.iter().next().map(|w| w.focused).unwrap_or(true);
    let focus_changed = is_focused != pause.music_was_focused;
    pause.music_was_focused = is_focused;

    for (player, mut music, mut sink) in &mut music_query {
        if !music.random_seek_done
            && let Some(_source) = audio_sources.get(&player.0)
        {
            music.random_seek_done = true;
            // Start near a pseudo-random point in the first half of the track (10-30s).
            let seed_secs = (time.elapsed_secs_f64() * 1000.0) as u64 % 25;
            let _ = sink.try_seek(Duration::from_secs(seed_secs));
        }

        if focus_changed && (auto_pause || is_focused) {
            if is_focused {
                sink.play();
            } else {
                sink.pause();
            }
        }

        if music.fade_elapsed_s < MUSIC_FADE_IN_TIME_S {
            music.fade_elapsed_s = (music.fade_elapsed_s + dt).min(MUSIC_FADE_IN_TIME_S);
        }
        let base_vol = MUSIC_FINAL_VOLUME * (music.fade_elapsed_s / MUSIC_FADE_IN_TIME_S);
        let desired = base_vol.max(0.0);
        if (sink.volume().to_linear() - desired).abs() > 1e-4 {
            sink.set_volume(Volume::Linear(desired));
        }
    }
}
