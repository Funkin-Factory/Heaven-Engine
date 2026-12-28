//! Mod menu (V-Slice `ModMenuState`, `preview/public-playtest`): turns mods on and off and
//! orders them, next to Boyfriend and Girlfriend in electric chairs. "Done" switches the power
//! on and reloads the game with the new list.
//!
//! [`model`] has the rules, [`cards`] draws the two lists, [`scene`] the chairs and
//! [`characters`] decides who sits in them.

mod ambience;
mod cards;
mod characters;
pub(crate) mod model;
mod scene;

#[cfg(test)]
pub(crate) use ambience::RoomSounds;
#[cfg(test)]
pub(crate) use cards::{CARD_H, CARD_Y, STRIDE, font_runs, min_scroll, scroll_to, visible_rows};
#[cfg(test)]
pub(crate) use characters::{CharacterFile, EMPTY_CHAIR, Owner, PINHEAD, cast};

use std::collections::BTreeSet;
use std::path::PathBuf;

use bevy::prelude::*;
use bevy::sprite::Anchor;
use bevy::text::TextLayoutInfo;

use crate::core::audio::backend::AudioSink;
use crate::core::missing_assets::report_user_file;
use crate::input::Controls;
use crate::mods::ModRegistry;
use crate::play::shaders::defs::SpriteFilter;
use crate::scripting::ScriptHost;
use crate::ui::char_select::atlas::{
    Actor, ActorLoad, ActorLook, ActorPiece, ActorPose, PieceQuery, SheetSource,
};
use crate::ui::char_select::{MenuKeys, labels};
use crate::ui::freeplay::FreeplayModel;
use crate::ui::genesis_style::{flx, load_menu_image, png_size, rect_tl, vcr_font, vcr_text};
use crate::ui::main_menu::{FREAKY_MENU_PATH, MainMenuState, MainMenuSubScreen};
use crate::ui::menu_scripts::{MenuScriptLook, MenuScriptRuntime};
use crate::ui::menu_shared::{ActiveScene, AppScene, MenuSharedState, play_menu_sfx};
use crate::ui::screen_fade::ScreenFade;
use crate::ui::script_errors::{ScriptErrorOverlay, backspace_swallowed};
use crate::ui::sprite_fx::MenuSpriteFx;
use crate::ui::stickers::StickerRng;
use crate::utils::constants::{SCREEN_HEIGHT, SCREEN_WIDTH};

use cards::{CardSprite, CardSprites, CardsView};
use model::{Accepted, Dir, Focus, HeldDir, ModLists, Moved};
use scene::{Scene, Stage};

const Z_BG: f32 = 30.0;
const Z_SHADOW: f32 = 30.5;
const Z_UI: f32 = 31.0;
const Z_LIST: f32 = 32.0;
/// What covers the lists but not the characters while the power goes out.
const Z_DARK: f32 = 34.5;
const Z_SCENE_SHADOW: f32 = 34.8;
const Z_SCENE: f32 = 35.0;
const Z_BUTTONS: f32 = 42.0;
const Z_BLACK: f32 = 45.0;

/// Offset of the drop shadows of the chairs, and of the rest of the screen.
const SHADOW: [f32; 2] = [2.0, 1.0];
const UI_SHADOW: f32 = 2.0;
const SHADOW_COLOR: [f32; 4] = [30.0 / 255.0, 30.0 / 255.0, 30.0 / 255.0, 169.0 / 255.0];
const DARK: [f32; 3] = [35.0 / 255.0, 35.0 / 255.0, 39.0 / 255.0];

const BOX_X: f32 = SCREEN_WIDTH * 0.047;
const BOX_Y: f32 = SCREEN_HEIGHT * 0.19;
const BOX_SCALE: Vec2 = Vec2::new(0.64, 0.67);
const BOX_GAP: f32 = 35.0;
const BUTTON_Y: f32 = SCREEN_HEIGHT * 0.89;
const FONT: &str = "ui/fonts/FunkinLingLong.otf";
const HINT: &str = "Drop packs into the mods folder to add new stuff";
/// How long a warning takes the place of the hint.
const WARNING_S: f32 = 4.0;

const SCROLL_SOUND: &str = "ui/main-menu/scroll-menu.ogg";
const CANCEL_SOUND: &str = "ui/main-menu/cancel-menu.ogg";
const DENY_SOUND: &str = "ui/quick-panel/sounds/menu-deny.ogg";

/// Frames to wait after everything loaded: textures upload and pipelines compile meanwhile.
const SETTLE_FRAMES: u32 = 8;
const RESCAN_S: f32 = 2.0;
/// From the end of the back button's animation to the main menu.
const LEAVE_S: f32 = 0.35;

fn shadow_fx() -> MenuSpriteFx {
    MenuSpriteFx::default().with(SpriteFilter::PureColor {
        color: SHADOW_COLOR,
    })
}

/// Everything the menu spawned.
#[derive(Component, Clone)]
struct ModMenuEntity;

/// Images that change while the menu is open.
#[derive(Component)]
struct ScreenSprite;

/// The mod menu while it is open.
#[derive(Resource, Default)]
struct ModMenu {
    screen: Option<Box<Screen>>,
}

#[derive(bevy::ecs::system::SystemParam)]
struct MenuIo<'w> {
    mods: ResMut<'w, ModRegistry>,
    asset_server: Res<'w, AssetServer>,
    layouts: ResMut<'w, Assets<TextureAtlasLayout>>,
    images: ResMut<'w, Assets<Image>>,
}

type ScreenSprites<'w, 's> = Query<
    'w,
    's,
    (
        &'static mut Sprite,
        &'static mut Transform,
        &'static mut Visibility,
    ),
    (With<ScreenSprite>, Without<CardSprite>, Without<ActorPiece>),
>;

#[derive(bevy::ecs::system::SystemParam)]
struct MenuQueries<'w, 's> {
    pieces: PieceQuery<'w, 's>,
    sprites: ScreenSprites<'w, 's>,
    cards: CardSprites<'w, 's>,
    texts: Query<'w, 's, &'static TextLayoutInfo>,
    hint: Query<'w, 's, (&'static mut Text2d, &'static mut TextColor, &'static Hint)>,
    sinks: Query<'w, 's, &'static mut AudioSink>,
    owned: Query<'w, 's, Entity, With<ModMenuEntity>>,
}

/// What was built with the old list of mods.
#[derive(bevy::ecs::system::SystemParam)]
struct Stale<'w> {
    script_host: Option<ResMut<'w, ScriptHost>>,
    menu_scripts: Option<ResMut<'w, MenuScriptRuntime>>,
    look: Option<ResMut<'w, MenuScriptLook>>,
    freeplay: Option<ResMut<'w, FreeplayModel>>,
}

/// The line under the title, or its shadow.
#[derive(Component)]
struct Hint {
    shadow: bool,
}

/// One of the buttons under the lists.
struct Button {
    entity: Entity,
    /// Plain, highlighted and inverted.
    images: [Handle<Image>; 3],
    /// Seconds since it was pressed.
    pressed_s: Option<f32>,
}

/// Scale and image of a button, `pressed_s` after it was accepted. 24 fps keyframes.
pub(crate) fn button_look(selected: bool, pressed_s: Option<f32>) -> (f32, usize) {
    match pressed_s.map(|s| (s * 24.0) as u32) {
        Some(0 | 1) => (0.61, 2),
        Some(2..=4) => (0.69, 1),
        Some(5..=8) => (0.65, 0),
        _ if selected => (0.72, 1),
        _ => (0.65, 0),
    }
}

const PRESS_S: f32 = 9.0 / 24.0;

impl Button {
    fn spawn(name: &str, x: f32, commands: &mut Commands, io: &MenuIo) -> Self {
        let images = ["", "-highlighted", "-inverted"].map(|suffix| {
            let path = format!("ui/mods/{name}{suffix}.png");
            load_menu_image(&io.mods, &io.asset_server, &path)
        });
        let size = png_size(&io.mods, &format!("ui/mods/{name}.png")).unwrap_or(Vec2::ONE);
        // It grows around the middle of its resting size.
        let middle = Vec2::new(x, BUTTON_Y) + size * 0.65 * 0.5;
        let entity = commands
            .spawn((
                Sprite::from_image(images[0].clone()),
                Transform::from_translation(flx(middle.x, middle.y, Z_BUTTONS)),
                Visibility::Visible,
                ScreenSprite,
                ModMenuEntity,
            ))
            .id();
        Self {
            entity,
            images,
            pressed_s: None,
        }
    }

    /// `true` when the press animation ends.
    fn step(&mut self, dt_s: f32, selected: bool, visible: bool, q: &mut ScreenSprites) -> bool {
        self.pressed_s = self.pressed_s.map(|s| s + dt_s);
        let ended = self.pressed_s.is_some_and(|s| s >= PRESS_S);
        if ended {
            self.pressed_s = None;
        }
        let (scale, image) = button_look(selected, self.pressed_s);
        if let Ok((mut sprite, mut tf, mut vis)) = q.get_mut(self.entity) {
            tf.scale = Vec3::new(scale, scale, 1.0);
            if let Some(image) = self.images.get(image).filter(|i| **i != sprite.image) {
                sprite.image = image.clone();
            }
            *vis = if visible {
                Visibility::Visible
            } else {
                Visibility::Hidden
            };
        }
        ended
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Phase {
    Loading(u32),
    Open,
    /// The back button plays its animations, then the menu closes.
    Leaving(Option<f32>),
    /// The power is on.
    Applying,
    Applied,
}

struct Back {
    load: ActorLoad,
    /// The arrow and its shadow.
    actors: Option<[Actor; 2]>,
}

struct Screen {
    phase: Phase,
    lists: ModLists,
    cards: CardsView,
    scene: Scene,
    ambience: Option<ambience::Ambience>,
    background: Entity,
    /// Covers everything but the characters during the shock, then the whole screen.
    dark: Entity,
    open_folder: Button,
    done: Button,
    back: Back,
    /// The menu's, and the one with the signs it does not have.
    fonts: [Handle<Font>; 2],
    warning_s: f32,
    held: HeldDir,
    rng: StickerRng,
    rescan_s: f32,
    folders: BTreeSet<PathBuf>,
}

fn folders(mods: &ModRegistry) -> BTreeSet<PathBuf> {
    mods.mod_folders().into_iter().collect()
}

impl Screen {
    fn new(commands: &mut Commands, io: &mut MenuIo) -> Self {
        let installed = io.mods.installed_mods();
        let active: Vec<_> = io.mods.mods.iter().map(|m| m.root.as_path()).collect();
        let lists = ModLists::new(&installed, &active);
        let font: Handle<Font> = io.asset_server.load(
            io.mods
                .resolve_asset_server_path(FONT)
                .unwrap_or_else(|| FONT.to_string()),
        );
        let size =
            |name: &str| png_size(&io.mods, &format!("ui/mods/{name}.png")).unwrap_or(Vec2::ONE);
        let mut image = |name: &str, at: Vec2, scale: Vec2, z: f32, shaded: bool| {
            let texture =
                load_menu_image(&io.mods, &io.asset_server, &format!("ui/mods/{name}.png"));
            let mut spawn = |at: Vec2, z: f32| {
                commands
                    .spawn((
                        Sprite::from_image(texture.clone()),
                        Anchor::TOP_LEFT,
                        Transform::from_translation(flx(at.x, at.y, z))
                            .with_scale(scale.extend(1.0)),
                        Visibility::Visible,
                        ModMenuEntity,
                    ))
                    .id()
            };
            let entity = spawn(at, z);
            if shaded {
                let shadow = spawn(at + UI_SHADOW, Z_SHADOW);
                commands.entity(shadow).insert(shadow_fx());
            }
            entity
        };
        let screen = Vec2::new(SCREEN_WIDTH, SCREEN_HEIGHT);
        let bg_scale = Vec2::new(0.66, 0.67);
        let bg_at = (screen - size("bg") * bg_scale) * 0.5;
        let background = image("bg", bg_at, bg_scale, Z_BG, false);
        let title_size = size("top-text") * bg_scale;
        let title_at = Vec2::new((SCREEN_WIDTH - title_size.x) * 0.5, SCREEN_HEIGHT * 0.035);
        image("top-text", title_at, bg_scale, Z_UI, true);
        let box_size = size("box") * BOX_SCALE;
        let right_x = BOX_X + box_size.x + BOX_GAP;
        for x in [BOX_X, right_x] {
            image("box", Vec2::new(x, BOX_Y), BOX_SCALE, Z_UI, true);
        }
        commands.entity(background).insert(ScreenSprite);

        let mut text = |value: &str, size: f32, x: f32, y: f32, color: Color, z: f32| {
            commands
                .spawn((
                    vcr_text(
                        &font,
                        value,
                        size,
                        color,
                        Anchor::TOP_CENTER,
                        Justify::Center,
                        flx(x, y, z),
                    ),
                    ModMenuEntity,
                ))
                .id()
        };
        let middle = box_size.x * 0.5;
        text(
            "DISABLED",
            32.0,
            BOX_X + middle,
            BOX_Y + 16.0,
            Color::WHITE,
            Z_LIST,
        );
        text(
            "ENABLED",
            32.0,
            right_x + middle,
            BOX_Y + 16.0,
            Color::WHITE,
            Z_LIST,
        );
        let [r, g, b, a] = SHADOW_COLOR;
        let hint_x = (BOX_X + right_x + box_size.x) * 0.5;
        let hints = [
            (0.0, Color::WHITE, Z_UI),
            (UI_SHADOW, Color::srgba(r, g, b, a), Z_SHADOW),
        ]
        .map(|(offset, color, z)| {
            let y = SCREEN_HEIGHT * 0.13 + 4.0;
            text(HINT, 32.0, hint_x + offset, y + offset, color, z)
        });
        for (part, hint) in hints.into_iter().enumerate() {
            commands
                .entity(hint)
                .insert((bevy::text::LetterSpacing::Px(5.0), TextLayout::no_wrap()));
            // Squashed around its middle.
            commands
                .entity(hint)
                .entry::<Transform>()
                .and_modify(|mut tf| tf.scale.y = 0.8);
            commands.entity(hint).insert(Hint { shadow: part == 1 });
        }
        let dark = commands
            .spawn((
                rect_tl(0.0, 0.0, SCREEN_WIDTH, SCREEN_HEIGHT, Z_DARK, Color::BLACK),
                ScreenSprite,
                ModMenuEntity,
            ))
            .insert(Visibility::Hidden)
            .id();

        let mut cards = CardsView::new(commands, [[BOX_X, BOX_Y], [right_x, BOX_Y]], box_size.y);
        let fonts = [font, vcr_font(&io.mods, &io.asset_server)];
        cards.rebuild(&lists, &[], &fonts, commands, io);
        let scene = Scene::new(right_x, &lists.enabled_roots(), io);
        let back = SheetSource {
            animations: labels(&[
                ("idle", "default", true),
                ("press", "press hold", false),
                ("hover", "highlighted", true),
                ("confirm", "confirm", false),
            ]),
            ..SheetSource::whole("ui/mods/back-arrow")
        };
        Self {
            phase: Phase::Loading(0),
            open_folder: Button::spawn("open-folder", BOX_X + 180.0, commands, io),
            done: Button::spawn("done", right_x + 375.6, commands, io),
            back: Back {
                load: ActorLoad::start(back, &io.mods, &io.asset_server, &mut io.layouts),
                actors: None,
            },
            folders: folders(&io.mods),
            lists,
            cards,
            scene,
            ambience: None,
            background,
            dark,
            fonts,
            warning_s: 0.0,
            held: HeldDir::default(),
            rng: StickerRng::from_time(),
            rescan_s: 0.0,
        }
    }

    /// Waits for the art. `true` once the menu can be seen.
    fn load(&mut self, commands: &mut Commands, io: &mut MenuIo) -> bool {
        self.scene.poll(io);
        self.back
            .load
            .poll(&io.mods, &io.asset_server, &mut io.layouts, &mut io.images);
        let Phase::Loading(frames) = self.phase else {
            return true;
        };
        if frames == 0 {
            if self.scene.loaded(&io.asset_server) && self.back.load.settled(&io.asset_server) {
                self.scene.show(commands, &mut self.rng, io);
                self.back.actors = self.back.load.ready().map(|sheet| {
                    [(Z_UI, MenuSpriteFx::default()), (Z_SHADOW, shadow_fx())].map(|(z, fx)| {
                        let look = ActorLook { z, fx, ..default() };
                        let mut actor = Actor::spawn(commands, sheet.clone(), look, ModMenuEntity);
                        actor.play("idle");
                        actor
                    })
                });
                self.phase = Phase::Loading(1);
            }
            return false;
        }
        self.phase = if frames > SETTLE_FRAMES {
            Phase::Open
        } else {
            Phase::Loading(frames + 1)
        };
        self.phase == Phase::Open
    }

    fn play_back(&mut self, clip: &str) {
        for actor in self.back.actors.iter_mut().flatten() {
            if actor.playback.clip != clip {
                actor.play(clip);
            }
        }
    }

    fn warn(&mut self, message: &str, q: &mut MenuQueries) {
        self.warning_s = WARNING_S;
        self.set_hint(message, Color::srgb(1.0, 0.45, 0.45), q);
    }

    fn set_hint(&self, message: &str, color: Color, q: &mut MenuQueries) {
        for (mut text, mut text_color, hint) in &mut q.hint {
            text.0 = message.to_string();
            if !hint.shadow {
                text_color.0 = color;
            }
        }
    }

    /// The selection changed: highlights what it is on now.
    fn follow_focus(&mut self) {
        let clip = if self.lists.focus == Focus::Back {
            "hover"
        } else {
            "idle"
        };
        self.play_back(clip);
        self.cards.reveal(&self.lists);
    }

    fn handle_input(
        &mut self,
        dt_s: f32,
        input: &MenuKeys,
        carry: bool,
        commands: &mut Commands,
        io: &mut MenuIo,
        q: &mut MenuQueries,
    ) {
        let sound = |commands: &mut Commands, io: &MenuIo, path: &str, volume: f32| {
            play_menu_sfx(commands, &io.mods, &io.asset_server, path, volume);
        };
        if input.back {
            sound(commands, io, CANCEL_SOUND, 0.4);
            self.leave();
            return;
        }
        if let Some((dir, repeat)) = self.held.update(input.just, input.held, dt_s) {
            let selected = self.lists.selected();
            match self.lists.navigate(dir, repeat, carry) {
                Moved::Nothing => {}
                Moved::Selection => {
                    sound(commands, io, SCROLL_SOUND, 0.4);
                    self.follow_focus();
                    self.cards.slide(&self.lists, dir);
                }
                Moved::Mod => self.cards.rearrange(&self.lists),
                Moved::Blocked => self.cards.nudge(selected, dir == Dir::Up),
            }
        }
        if !input.accept {
            return;
        }
        self.held.release();
        let selected = self.lists.selected();
        match self.lists.accept() {
            Accepted::Nothing => sound(commands, io, SCROLL_SOUND, 0.4),
            Accepted::Toggled => {
                sound(commands, io, SCROLL_SOUND, 0.4);
                self.cards.rearrange(&self.lists);
            }
            Accepted::Denied => {
                sound(commands, io, DENY_SOUND, 0.7);
                self.cards.flash(selected);
            }
            Accepted::Missing(id) => {
                sound(commands, io, DENY_SOUND, 0.7);
                self.cards.flash(selected);
                self.warn(&format!("It needs the mod \"{id}\""), q);
            }
            Accepted::Button(button) => {
                sound(commands, io, SCROLL_SOUND, 0.4);
                match button {
                    Focus::OpenFolder => self.open_folder.pressed_s = Some(0.0),
                    Focus::Done => {
                        self.done.pressed_s = Some(0.0);
                        self.phase = Phase::Applying;
                        let roots = self.lists.enabled_roots();
                        self.scene.shock(&roots, commands, &mut self.rng, io);
                    }
                    _ => self.leave(),
                }
            }
        }
    }

    fn leave(&mut self) {
        self.phase = Phase::Leaving(None);
        self.play_back("press");
    }

    /// Looks for mods added to or removed from the folder.
    fn rescan(&mut self, commands: &mut Commands, io: &mut MenuIo) {
        let now = folders(&io.mods);
        if now == self.folders {
            return;
        }
        self.folders = now;
        let added = self.lists.sync(&io.mods.installed_mods());
        self.cards
            .rebuild(&self.lists, &added, &self.fonts, commands, io);
        self.follow_focus();
    }

    fn draw(&mut self, dt_s: f32, mods_dir: &std::path::Path, q: &mut MenuQueries) {
        let stage = self.scene.stage;
        let buttons = !matches!(stage, Stage::Blackout(_)) && self.phase != Phase::Applied;
        let focus = |button: Focus| self.lists.focus == button;
        let quiet = stage == Stage::Quiet;
        let [folder, done] = [focus(Focus::OpenFolder), focus(Focus::Done) && quiet];
        if self.open_folder.step(dt_s, folder, buttons, &mut q.sprites) {
            crate::ui::quick_panel::open_mods_folder(mods_dir);
        }
        self.done.step(dt_s, done, buttons, &mut q.sprites);
        // The background comes back from the dark.
        let light = match stage {
            Stage::Aftermath(s) => s.min(1.0),
            _ => 1.0,
        };
        if let Ok((mut sprite, ..)) = q.sprites.get_mut(self.background) {
            let [r, g, b] = DARK.map(|dark| dark + (1.0 - dark) * light);
            sprite.color = Color::srgb(r, g, b);
        }
        if let Ok((mut sprite, mut tf, mut vis)) = q.sprites.get_mut(self.dark) {
            let cover = match stage {
                _ if self.phase == Phase::Applied => Some((Color::BLACK, Z_BLACK)),
                Stage::Blackout(_) => Some((Color::srgb_from_array(DARK), Z_DARK)),
                Stage::Aftermath(s) if s < scene::FLASH_S => Some((Color::WHITE, Z_DARK)),
                _ => None,
            };
            *vis = match cover {
                Some((color, z)) => {
                    sprite.color = color;
                    tf.translation.z = z;
                    Visibility::Visible
                }
                None => Visibility::Hidden,
            };
        }
        self.cards.update(dt_s, &self.lists, &mut q.cards, &q.texts);
        self.scene.draw(&mut q.pieces);
        if let Some([arrow, shadow]) = &mut self.back.actors {
            let ended = arrow.step(dt_s);
            shadow.playback = arrow.playback.clone();
            let size = arrow.sheet.size();
            // Placed by the corner of the scaled sprite, in the middle of the title's height.
            let title_middle = SCREEN_HEIGHT * 0.035 + 64.0 * 0.67 * 0.5;
            let corner = [BOX_X - 50.0, title_middle - size[1] * 0.7 * 0.5 + 3.0];
            for (actor, offset) in [(&*arrow, 0.0), (&*shadow, UI_SHADOW)] {
                actor.draw(
                    &mut q.pieces,
                    ActorPose {
                        pos: [
                            corner[0] - size[0] * 0.15 + offset,
                            corner[1] - size[1] * 0.15 + offset,
                        ],
                        scale: [0.7; 2],
                        alpha: 1.0,
                    },
                );
            }
            if ended && self.phase == Phase::Leaving(None) {
                if arrow.playback.clip == "press" {
                    self.play_back("confirm");
                } else {
                    self.phase = Phase::Leaving(Some(0.0));
                }
            }
        } else if self.phase == Phase::Leaving(None) {
            self.phase = Phase::Leaving(Some(0.0));
        }
    }
}

/// Drops the songs of the old list of mods. Both go together: the main menu is still active while
/// it fades out, and Freeplay would rate the old songs again, some of which are no longer there,
/// and never the new ones.
pub(crate) fn forget_songs(menu: &mut MainMenuState, freeplay: Option<&mut FreeplayModel>) {
    menu.songs.clear();
    if let Some(freeplay) = freeplay {
        let view_mode = freeplay.view_mode;
        *freeplay = FreeplayModel::default();
        freeplay.view_mode = view_mode;
    }
}

impl Stale<'_> {
    /// Applies the list and forgets what the old one left behind.
    fn apply(
        &mut self,
        lists: &ModLists,
        io: &mut MenuIo,
        shared: &mut MenuSharedState,
        menu: &mut MainMenuState,
    ) {
        let result = io
            .mods
            .set_mod_list(lists.enabled_ids(), lists.disabled_ids());
        if let Err(err) = result {
            report_user_file(
                &heaven_app::resolve_user_paths().mod_list_file(),
                format!("the mod list was not saved: {err}"),
            );
        }
        info!("[ModMenu] enabled mods: {:?}", io.mods.active_mod_ids());
        if let Some(host) = &mut self.script_host {
            let preferences = host.preferences().clone();
            **host = ScriptHost::with_registry_and_preferences(io.mods.clone(), preferences);
        }
        if let Some(runtime) = &mut self.menu_scripts {
            **runtime = MenuScriptRuntime::default();
        }
        if let Some(look) = &mut self.look {
            // Later than any generation already applied, so that the screens notice.
            let generation = look.generation + 1;
            **look = MenuScriptLook::default();
            look.generation = generation;
        }
        forget_songs(menu, self.freeplay.as_deref_mut());
        shared.clear_menu_sfx_cache();
    }
}

#[allow(clippy::too_many_arguments)] // Bevy system: one parameter per resource it uses.
fn tick_mod_menu_system(
    time: Res<Time>,
    mut commands: Commands,
    keys: Res<ButtonInput<KeyCode>>,
    controls: Res<Controls>,
    error_overlay: Option<Res<ScriptErrorOverlay>>,
    app_scene: Res<AppScene>,
    mut mod_menu: ResMut<ModMenu>,
    mut fade: ResMut<ScreenFade>,
    mut shared: ResMut<MenuSharedState>,
    mut menu: ResMut<MainMenuState>,
    mut io: MenuIo,
    mut stale: Stale,
    mut q: MenuQueries,
) {
    let in_menu = app_scene.current == ActiveScene::MainMenu && menu.active;
    if !in_menu || menu.sub_screen != MainMenuSubScreen::Mods {
        if mod_menu.screen.take().is_some() {
            for entity in &q.owned {
                commands.entity(entity).despawn();
            }
            fade.release();
            if shared.current_track == ambience::MUSIC {
                shared.stop_menu_music(&mut commands);
                if in_menu {
                    shared.ensure_menu_music(
                        &mut commands,
                        &io.mods,
                        &io.asset_server,
                        FREAKY_MENU_PATH,
                        0.5,
                        false,
                    );
                }
            }
        }
        return;
    }
    let screen = mod_menu
        .screen
        .get_or_insert_with(|| Box::new(Screen::new(&mut commands, &mut io)));
    let dt_s = time.delta_secs().min(0.1);
    let loading = matches!(screen.phase, Phase::Loading(_));
    if loading {
        fade.hold();
    }
    if screen.load(&mut commands, &mut io) && loading {
        fade.release();
        screen.ambience = Some(ambience::Ambience::start(&mut commands, &mut shared, &io));
        screen.follow_focus();
    }

    if let Some(ambience) = &mut screen.ambience {
        ambience.step(dt_s, &mut screen.rng, &mut commands, &io);
    }
    let blocked = fade.blocks_input() || shared.pending_scene.is_some();
    let swallow_backspace = backspace_swallowed(error_overlay.as_deref());
    let input = MenuKeys::read(&keys, &controls, blocked, swallow_backspace);
    match screen.phase {
        Phase::Open => {
            let carry = keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]);
            screen.handle_input(dt_s, &input, carry, &mut commands, &mut io, &mut q);
            screen.rescan_s += dt_s;
            if screen.rescan_s >= RESCAN_S {
                screen.rescan_s = 0.0;
                screen.rescan(&mut commands, &mut io);
            }
        }
        Phase::Leaving(Some(s)) if s < LEAVE_S => screen.phase = Phase::Leaving(Some(s + dt_s)),
        Phase::Leaving(Some(_)) if menu.pending_sub_screen.is_none() => {
            play_menu_sfx(&mut commands, &io.mods, &io.asset_server, CANCEL_SOUND, 1.0);
            fade.start();
            menu.pending_sub_screen = Some(MainMenuSubScreen::Root);
        }
        Phase::Applying if input.accept => screen.scene.skip_shock(),
        _ => {}
    }
    if screen.warning_s > 0.0 {
        screen.warning_s -= dt_s;
        if screen.warning_s <= 0.0 {
            screen.set_hint(HINT, Color::WHITE, &mut q);
        }
    }
    if !loading && screen.phase != Phase::Applied {
        let leaving = screen.phase != Phase::Open;
        let over = screen.scene.step(
            dt_s,
            leaving,
            &mut commands,
            &mut screen.rng,
            &io,
            &mut q.sinks,
        );
        if over {
            screen.phase = Phase::Applied;
            stale.apply(&screen.lists, &mut io, &mut shared, &mut menu);
            shared.transition_to(ActiveScene::Title, 0.1);
        }
    }
    screen.draw(dt_s, &io.mods.mods_dir, &mut q);
}

/// The menu's sprites must be placed before their effects are.
pub struct ModMenuPlugin;

impl Plugin for ModMenuPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ModMenu>().add_systems(
            Update,
            tick_mod_menu_system
                .run_if(resource_exists::<ModRegistry>)
                .after(crate::ui::main_menu::tick_main_menu_system)
                .before(crate::ui::sprite_fx::sync_menu_sprite_fx),
        );
    }
}
