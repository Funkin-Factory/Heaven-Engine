//! The electric chairs next to the lists (V-Slice `ModMenuScene`): Boyfriend, Girlfriend or the
//! characters of the enabled mods, the battery with its wires, and the shock that applies the
//! new list.

use std::collections::HashMap;
use std::time::Duration;

use bevy::prelude::*;

use super::ambience::play;
use super::characters::{CharacterFile, EMPTY_CHAIR, Owner, PINHEAD, Seat, cast};
use super::{MenuIo, ModMenuEntity, SHADOW, Z_SCENE, Z_SCENE_SHADOW, shadow_fx};
use crate::core::audio::backend::{AudioSink, AudioSinkPlayback};
use crate::play::shaders::defs::SpriteFilter;
use crate::ui::char_select::atlas::{
    Actor, ActorLoad, ActorLook, ActorPose, PieceQuery, Sheet, SheetKind, SheetSource,
    WHOLE_TIMELINE,
};
use crate::ui::char_select::labels;
use crate::ui::sprite_fx::MenuSpriteFx;
use crate::ui::stickers::StickerRng;

const SHOCK_S: f32 = 81.0 / 24.0;
const BLACKOUT_S: f32 = 2.0 / 24.0;
pub(super) const FLASH_S: f32 = 1.0 / 24.0;
const CLOUD_FADE_S: f32 = 62.0 / 24.0;
const CRISPY_SOUND_S: f32 = 0.7;
const GIRLFRIEND_MOVES_S: f32 = 0.3;
/// The new list applies this long after the shock.
const AFTERMATH_S: f32 = 2.5;
/// Where the electrocution sound continues when the shock ends.
const SHOCK_SOUND_END: Duration = Duration::from_millis(83 * 1000 / 24);
const SPARK_WAIT_S: [i32; 2] = [6, 20];
const SPARKS: usize = 11;
/// Pinhead's own green, which his random colour replaces, and how close a hue must be to it.
const PINHEAD_GREEN: [f32; 3] = [0.0, 1.0, 0.04];
const PINHEAD_THRESHOLD: f32 = 0.12;

/// World z of a V-Slice `zIndex` of this scene.
fn z(index: f32) -> f32 {
    Z_SCENE + index * 0.05
}

/// A sprite of the scene and its drop shadow.
struct Prop {
    actor: Actor,
    shadow: Option<Actor>,
    pos: [f32; 2],
    scale: [f32; 2],
    /// `pos` is the corner of the scaled sprite (`updateHitbox`), not of the unscaled one.
    from_corner: bool,
    alpha: f32,
    visible: bool,
    shaded: bool,
}

impl Prop {
    fn new(commands: &mut Commands, sheet: &std::sync::Arc<Sheet>, z_index: f32) -> Self {
        let mut actor =
            |look: ActorLook| Actor::spawn(commands, sheet.clone(), look, ModMenuEntity);
        Self {
            actor: actor(ActorLook {
                z: z(z_index),
                ..default()
            }),
            shadow: Some(actor(ActorLook {
                z: Z_SCENE_SHADOW,
                fx: shadow_fx(),
                ..default()
            })),
            pos: [0.0; 2],
            scale: [1.0; 2],
            from_corner: true,
            alpha: 1.0,
            visible: true,
            shaded: true,
        }
    }

    /// Smoke and sparks have no shadow.
    fn unshaded(
        commands: &mut Commands,
        sheet: &std::sync::Arc<Sheet>,
        z_index: f32,
        stage_matrix: bool,
    ) -> Self {
        Self {
            actor: Actor::spawn(
                commands,
                sheet.clone(),
                ActorLook {
                    z: z(z_index),
                    stage_matrix,
                    ..default()
                },
                ModMenuEntity,
            ),
            shadow: None,
            pos: [0.0; 2],
            scale: [1.0; 2],
            from_corner: !stage_matrix,
            alpha: 1.0,
            visible: false,
            shaded: false,
        }
    }

    fn at(mut self, x: f32, y: f32, scale: f32) -> Self {
        self.pos = [x, y];
        self.scale = [scale; 2];
        self
    }

    fn playing(mut self, clip: &str) -> Self {
        self.actor.play(clip);
        self
    }

    fn draw(&mut self, pieces: &mut PieceQuery) {
        if !self.visible {
            self.actor.hide(pieces);
            if let Some(shadow) = &self.shadow {
                shadow.hide(pieces);
            }
            return;
        }
        let size = self.actor.sheet.size();
        let grown = |axis: usize| {
            if self.from_corner {
                size[axis] * 0.5 * (self.scale[axis] - 1.0)
            } else {
                0.0
            }
        };
        let pose = ActorPose {
            pos: [self.pos[0] + grown(0), self.pos[1] + grown(1)],
            scale: self.scale,
            alpha: self.alpha,
        };
        self.actor.draw(pieces, pose);
        if let Some(shadow) = &mut self.shadow {
            if self.shaded {
                shadow.playback = self.actor.playback.clone();
                shadow.draw(
                    pieces,
                    ActorPose {
                        pos: [pose.pos[0] + SHADOW[0], pose.pos[1] + SHADOW[1]],
                        ..pose
                    },
                );
            } else {
                shadow.hide(pieces);
            }
        }
    }

    fn despawn(self, commands: &mut Commands) {
        self.actor.despawn(commands);
        if let Some(shadow) = self.shadow {
            shadow.despawn(commands);
        }
    }
}

/// A chair and who sits in it.
struct Sitter {
    seat: Seat,
    file: CharacterFile,
    prop: Option<Prop>,
    colour: [f32; 3],
    /// Scene time of the next blink, and how far apart they can be after one.
    blink_s: f32,
    held: bool,
}

impl Sitter {
    fn has(&self, clip: &str) -> bool {
        self.prop
            .as_ref()
            .is_some_and(|p| p.actor.sheet.clip_len(clip).is_some())
    }

    fn play(&mut self, clip: &str) {
        if let Some(prop) = &mut self.prop {
            prop.actor.play(clip);
            prop.shaded = clip != "electrocuted";
        }
    }

    fn is_playing(&self, clip: &str) -> bool {
        self.prop
            .as_ref()
            .is_some_and(|p| p.actor.playback.clip == clip)
    }

    fn set_fx(&mut self, commands: &mut Commands, fx: MenuSpriteFx) {
        if let Some(prop) = &mut self.prop {
            prop.actor.set_fx(commands, fx);
        }
    }

    fn pinhead_fx(&self) -> MenuSpriteFx {
        MenuSpriteFx::default().with(SpriteFilter::ReplaceColor {
            from: PINHEAD_GREEN,
            to: self.colour,
            threshold: PINHEAD_THRESHOLD,
        })
    }
}

struct Props {
    battery: Option<Prop>,
    gf_wire: Option<Prop>,
    bg_wires: Option<Prop>,
    bottom_wires: Option<Prop>,
    top_wires: Option<Prop>,
    smoke: [Option<Prop>; 2],
    cloud: Option<Prop>,
    sparks: Option<Prop>,
}

impl Props {
    fn wires(&mut self) -> impl Iterator<Item = &mut Prop> {
        [
            &mut self.battery,
            &mut self.gf_wire,
            &mut self.bg_wires,
            &mut self.bottom_wires,
            &mut self.top_wires,
        ]
        .into_iter()
        .flatten()
    }

    fn all(&mut self) -> impl Iterator<Item = &mut Prop> {
        let [bf, gf] = &mut self.smoke;
        [
            &mut self.battery,
            &mut self.gf_wire,
            &mut self.bg_wires,
            &mut self.bottom_wires,
            &mut self.top_wires,
            bf,
            gf,
            &mut self.cloud,
            &mut self.sparks,
        ]
        .into_iter()
        .flatten()
    }
}

/// Seconds into each part of the shock.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Stage {
    Quiet,
    Shock(f32),
    /// Everything is dark except the characters, in white.
    Blackout(f32),
    Aftermath(f32),
}

pub(super) struct Scene {
    battery: [f32; 2],
    sheets: HashMap<String, ActorLoad>,
    seats: [Seat; 2],
    props: Option<Props>,
    sitters: Vec<Sitter>,
    /// The ones that take the chairs after the shock, hidden until then.
    next: Vec<Sitter>,
    next_frames: u32,
    pub(super) stage: Stage,
    time_s: f32,
    spark_wait_s: f32,
    last_spark: usize,
    shock_sound: Option<Entity>,
    crispy_heard: bool,
}

fn seat_key(seat: &Seat) -> String {
    match &seat.owner {
        Owner::Mod(root) => format!("{}:{}", root.display(), seat.id),
        _ => format!("base:{}", seat.id),
    }
}

impl Scene {
    pub(super) fn new(right_box_x: f32, mod_roots: &[std::path::PathBuf], io: &mut MenuIo) -> Self {
        let mut scene = Self {
            battery: [right_box_x + 475.6, 79.2],
            sheets: HashMap::new(),
            seats: cast(mod_roots),
            props: None,
            sitters: Vec::new(),
            next: Vec::new(),
            next_frames: 0,
            stage: Stage::Quiet,
            time_s: 0.0,
            spark_wait_s: 0.0,
            last_spark: 0,
            shock_sound: None,
            crispy_heard: false,
        };
        let spark_names: Vec<String> = (1..=SPARKS).map(|n| format!("spark {n}")).collect();
        let mut spark_clips: Vec<(&str, &str, bool)> = spark_names
            .iter()
            .map(|name| (name.as_str(), name.as_str(), false))
            .collect();
        spark_clips.extend([
            ("electrocution", "electrocution", true),
            ("end", "end", false),
        ]);
        let sheets: [(&str, SheetKind, &[(&str, &str, bool)]); 8] = [
            ("carbattery", SheetKind::Sparrow, &[("idle", "idle", true)]),
            (
                "gfwire",
                SheetKind::Sparrow,
                &[
                    ("idle", "idle0", false),
                    ("idle-emptychair", "idle empty chair0", false),
                    ("shock", "shock", false),
                ],
            ),
            ("bgwires", SheetKind::Sparrow, &[("idle", "", false)]),
            (
                "foreground-wires-bottom",
                SheetKind::Animate,
                &[
                    ("idle", "idle", true),
                    ("idle-pinhead", "idle pinhead", true),
                    ("shock", "shock", true),
                    ("end", "end", false),
                ],
            ),
            (
                "foreground-wires-top",
                SheetKind::Animate,
                &[
                    ("idle", "idle", true),
                    ("shock", "shock", true),
                    ("end", "end", false),
                ],
            ),
            (
                "smoke",
                SheetKind::Sparrow,
                &[("idle", "retry_smoke", true)],
            ),
            ("smoke-cloud", SheetKind::Animate, &[]),
            ("sparks", SheetKind::Animate, &spark_clips),
        ];
        for (name, kind, clips) in sheets {
            let source = SheetSource {
                kind,
                animations: labels(clips),
                ..SheetSource::whole(&format!("ui/mods/{name}"))
            };
            scene.load(name.to_string(), source, io);
        }
        scene.load_seats(io);
        scene
    }

    fn load(&mut self, key: String, source: SheetSource, io: &mut MenuIo) {
        self.sheets.entry(key).or_insert_with(|| {
            ActorLoad::start(source, &io.mods, &io.asset_server, &mut io.layouts)
        });
    }

    fn load_seats(&mut self, io: &mut MenuIo) {
        for seat in self.seats.clone() {
            let key = seat_key(&seat);
            if !self.sheets.contains_key(&key) {
                let source = CharacterFile::read(&seat, &io.mods).sheet(&seat);
                self.load(key, source, io);
            }
        }
    }

    /// Advances the loads; a character that cannot be loaded becomes Pinhead.
    pub(super) fn poll(&mut self, io: &mut MenuIo) {
        for load in self.sheets.values_mut() {
            load.poll(&io.mods, &io.asset_server, &mut io.layouts, &mut io.images);
        }
        let mut replaced = false;
        for seat in &mut self.seats {
            let failed = matches!(self.sheets.get(&seat_key(seat)), Some(ActorLoad::Failed));
            if failed && seat.id != PINHEAD {
                *seat = Seat {
                    id: PINHEAD.to_string(),
                    owner: Owner::Nobody,
                };
                replaced = true;
            }
        }
        if replaced {
            self.load_seats(io);
        }
    }

    pub(super) fn loaded(&self, asset_server: &AssetServer) -> bool {
        self.sheets.values().all(|load| load.settled(asset_server))
    }

    fn sheet(&self, name: &str) -> Option<&std::sync::Arc<Sheet>> {
        self.sheets.get(name)?.ready()
    }

    /// Creates everything once it is loaded.
    pub(super) fn show(&mut self, commands: &mut Commands, rng: &mut StickerRng, io: &MenuIo) {
        let [x, y] = self.battery;
        let [[bf_x, bf_y], [gf_x, gf_y]] = [self.chair(0), self.chair(1)];
        let mut prop = |name: &str, z_index: f32| {
            self.sheet(name)
                .map(|sheet| Prop::new(commands, sheet, z_index))
        };
        let battery = prop("carbattery", 20.0).map(|p| p.at(x, y, 0.75).playing("idle"));
        let gf_wire = prop("gfwire", 21.0).map(|p| p.at(x - 117.0, y - 18.0, 0.7));
        let bg_wires =
            prop("bgwires", 10.0).map(|p| p.at(x + 75.0, y + 170.0, 0.7).playing("idle"));
        let bottom_wires =
            prop("foreground-wires-bottom", 35.0).map(|p| p.at(bf_x - 144.0, bf_y + 446.5, 0.7));
        let top_wires =
            prop("foreground-wires-top", 35.0).map(|p| p.at(bf_x + 257.5, bf_y - 90.0, 0.7));
        let mut light = |name: &str, z_index: f32, stage_matrix: bool| {
            self.sheet(name)
                .map(|sheet| Prop::unshaded(commands, sheet, z_index, stage_matrix))
        };
        let mut smoke = [(bf_x, bf_y, 40.0, 13), (gf_x, gf_y, 35.0, 0)].map(
            |(chair_x, chair_y, z_index, frame)| {
                light("smoke", z_index, false).map(|p| {
                    let mut p = p.at(chair_x + 70.0, chair_y - 180.0, 0.5).playing("idle");
                    p.alpha = 0.67;
                    p.actor.playback.frame = frame;
                    p
                })
            },
        );
        for prop in smoke.iter_mut().flatten() {
            prop.visible = false;
        }
        let cloud = light("smoke-cloud", 100.0, false).map(|p| p.at(x - 415.0, -450.0, 0.75));
        let sparks = light("sparks", 101.0, true);
        self.props = Some(Props {
            battery,
            gf_wire,
            bg_wires,
            bottom_wires,
            top_wires,
            smoke,
            cloud,
            sparks,
        });
        self.wait_for_spark(rng);
        self.sitters = self.seat_all(commands, rng, io, true);
        self.settle_wires();
    }

    /// Flixel position of a chair: Boyfriend's or Girlfriend's.
    fn chair(&self, index: usize) -> [f32; 2] {
        let [x, y] = self.battery;
        [x - 119.0 - 166.0 * index as f32, y + 50.0]
    }

    /// The characters of [`Self::seats`], hidden unless the menu is `opening`.
    fn seat_all(
        &self,
        commands: &mut Commands,
        rng: &mut StickerRng,
        io: &MenuIo,
        opening: bool,
    ) -> Vec<Sitter> {
        let mut sitters = Vec::new();
        for (index, seat) in self.seats.iter().enumerate() {
            let girlfriend = index == 1;
            let file = CharacterFile::read(seat, &io.mods);
            // `FlxColor.fromHSL` with V-Slice's ranges.
            let colour = Color::hsl(
                rng.range_f32(0.0, 360.0),
                rng.range_f32(75.0, 80.0) / 240.0,
                rng.range_f32(80.0, 159.0) / 240.0,
            )
            .to_srgba();
            let mut sitter = Sitter {
                seat: seat.clone(),
                prop: None,
                colour: [colour.red, colour.green, colour.blue],
                blink_s: self.time_s
                    + if girlfriend { 6.0 } else { 0.0 }
                    + rng.range_f32(0.0, 1.0)
                    + rng.range_f32(0.0, if girlfriend { 4.0 } else { 6.0 }),
                held: false,
                file,
            };
            if let Some(sheet) = self.sheet(&seat_key(seat)) {
                let z_index = if girlfriend { 25.0 } else { 30.0 };
                let matrix = sitter.file.stage_matrix();
                let look = |z: f32, fx: MenuSpriteFx| ActorLook {
                    z,
                    stage_matrix: matrix,
                    fx,
                    ..default()
                };
                let fx = if seat.id == PINHEAD {
                    sitter.pinhead_fx()
                } else {
                    MenuSpriteFx::default()
                };
                let base = if matrix {
                    [0.0, 0.0]
                } else {
                    self.chair(index)
                };
                let mut prop = Prop {
                    actor: Actor::spawn(
                        commands,
                        sheet.clone(),
                        look(z(z_index), fx),
                        ModMenuEntity,
                    ),
                    shadow: Some(Actor::spawn(
                        commands,
                        sheet.clone(),
                        look(Z_SCENE_SHADOW, shadow_fx()),
                        ModMenuEntity,
                    )),
                    pos: [
                        base[0] + sitter.file.offsets[0],
                        base[1] + sitter.file.offsets[1],
                    ],
                    scale: [sitter.file.scale; 2],
                    from_corner: false,
                    alpha: 1.0,
                    visible: opening,
                    shaded: true,
                };
                prop.actor.play("idle");
                if opening && let Some(len) = sheet.clip_len("idle") {
                    prop.actor.playback.frame = sitter
                        .file
                        .starting_frame(girlfriend)
                        .min(len.saturating_sub(1));
                }
                sitter.prop = Some(prop);
            }
            sitters.push(sitter);
        }
        sitters
    }

    /// The wires that go with who is sitting.
    fn settle_wires(&mut self) {
        let (Some(props), [bf, gf]) = (&mut self.props, &self.sitters[..]) else {
            return;
        };
        let empty = gf.seat.id == EMPTY_CHAIR;
        if let Some(wire) = &mut props.gf_wire {
            wire.visible = !gf.file.has_custom_wires;
            wire.actor.set_z(z(if empty { 26.0 } else { 21.0 }));
            wire.actor
                .play(if empty { "idle-emptychair" } else { "idle" });
        }
        if let Some(wires) = &mut props.top_wires {
            wires.visible = !bf.file.has_custom_wires;
            wires.actor.play("idle");
        }
        if let Some(wires) = &mut props.bottom_wires {
            wires.actor.play(if bf.file.use_small_wire {
                "idle-pinhead"
            } else {
                "idle"
            });
        }
    }

    fn wait_for_spark(&mut self, rng: &mut StickerRng) {
        self.spark_wait_s = rng.range_i32(SPARK_WAIT_S[0], SPARK_WAIT_S[1]) as f32;
    }

    /// Turns the power on; the characters of `mod_roots` load meanwhile.
    pub(super) fn shock(
        &mut self,
        mod_roots: &[std::path::PathBuf],
        commands: &mut Commands,
        rng: &mut StickerRng,
        io: &mut MenuIo,
    ) {
        if self.stage != Stage::Quiet {
            return;
        }
        self.stage = Stage::Shock(0.0);
        self.seats = cast(mod_roots);
        self.load_seats(io);
        for sitter in &mut self.sitters {
            sitter.play("electrocuted");
            sitter.held = false;
            if let Some(prop) = &mut sitter.prop
                && let Some(len) = prop.actor.sheet.clip_len("electrocuted")
            {
                prop.actor.playback.frame = rng.index(len);
            }
            if sitter.seat.id == PINHEAD {
                sitter.colour = sitter.colour.map(|c| (c * 1.8).min(1.0));
                let fx = sitter.pinhead_fx();
                sitter.set_fx(commands, fx);
            }
        }
        if let Some(props) = &mut self.props {
            for wire in [
                &mut props.gf_wire,
                &mut props.bottom_wires,
                &mut props.top_wires,
            ]
            .into_iter()
            .flatten()
            {
                wire.visible = true;
                wire.shaded = false;
                wire.actor.play("shock");
            }
            if let Some(battery) = &mut props.battery {
                battery.shaded = false;
            }
            if let Some(sparks) = &mut props.sparks {
                sparks.visible = true;
                sparks.actor.play("electrocution");
            }
        }
        let sound = "ui/mods/sounds/sparks/electrocution.ogg";
        self.shock_sound = Some(play(commands, io, sound));
    }

    /// Jumps to the end of the shock.
    pub(super) fn skip_shock(&mut self) {
        if matches!(self.stage, Stage::Shock(_)) {
            self.stage = Stage::Shock(SHOCK_S);
        }
    }

    /// One frame. `true` once the shock and what follows have been seen.
    pub(super) fn step(
        &mut self,
        dt_s: f32,
        leaving: bool,
        commands: &mut Commands,
        rng: &mut StickerRng,
        io: &MenuIo,
        sinks: &mut Query<&mut AudioSink>,
    ) -> bool {
        self.time_s += dt_s;
        self.play_clips(dt_s, rng);
        match self.stage {
            Stage::Quiet => {
                if !leaving {
                    self.blink(rng);
                }
                self.spark(dt_s, commands, rng, io);
            }
            Stage::Shock(s) if s + dt_s < SHOCK_S => self.stage = Stage::Shock(s + dt_s),
            Stage::Shock(_) => self.black_out(commands),
            Stage::Blackout(s) => {
                self.stage = Stage::Blackout(s + dt_s);
                if s + dt_s >= BLACKOUT_S && self.next_frames > 0 {
                    self.restore(commands, io, sinks);
                }
            }
            Stage::Aftermath(s) => {
                let s = s + dt_s;
                self.stage = Stage::Aftermath(s);
                if let Some(cloud) = self.props.as_mut().and_then(|p| p.cloud.as_mut()) {
                    cloud.alpha = (1.0 - s / CLOUD_FADE_S).max(0.0);
                }
                let burnt = |sitter: &Sitter| sitter.is_playing("crispy");
                if s >= CRISPY_SOUND_S && !self.crispy_heard && self.sitters.iter().all(burnt) {
                    self.crispy_heard = true;
                    play(commands, io, "ui/mods/sounds/crispy.ogg");
                }
                if s >= GIRLFRIEND_MOVES_S {
                    for sitter in &mut self.sitters {
                        sitter.held = false;
                    }
                }
                return s >= AFTERMATH_S;
            }
        }
        // The next characters wait hidden, with their entities already made.
        if matches!(self.stage, Stage::Shock(_) | Stage::Blackout(_)) {
            if !self.next.is_empty() {
                self.next_frames += 1;
            } else if self.loaded(&io.asset_server) {
                self.next = self.seat_all(commands, rng, io, false);
            }
        }
        false
    }

    fn play_clips(&mut self, dt_s: f32, rng: &mut StickerRng) {
        for (sitter, after_s) in self.sitters.iter_mut().zip([5.0, 9.0]) {
            if sitter.held {
                continue;
            }
            let ended = sitter
                .prop
                .as_mut()
                .is_some_and(|prop| prop.actor.step(dt_s));
            if ended {
                sitter.blink_s =
                    self.time_s + rng.range_f32(0.0, 1.0) + rng.range_f32(0.0, after_s);
                if sitter.is_playing("crispy") && sitter.has("crispy-loop") {
                    sitter.play("crispy-loop");
                }
            }
        }
        let Some(props) = &mut self.props else {
            return;
        };
        let powered = matches!(self.stage, Stage::Shock(_));
        for prop in [
            &mut props.gf_wire,
            &mut props.bottom_wires,
            &mut props.top_wires,
            &mut props.cloud,
        ]
        .into_iter()
        .chain(&mut props.smoke)
        .chain(powered.then_some(&mut props.battery))
        .flatten()
        {
            if prop.visible {
                prop.actor.step(dt_s);
            }
        }
        if let Some(sparks) = &mut props.sparks
            && sparks.visible
            && sparks.actor.step(dt_s)
        {
            sparks.visible = false;
            self.wait_for_spark(rng);
        }
    }

    fn blink(&mut self, rng: &mut StickerRng) {
        for (sitter, after_s) in self.sitters.iter_mut().zip([6.0, 8.0]) {
            let finished = sitter
                .prop
                .as_ref()
                .is_some_and(|prop| prop.actor.playback.finished);
            if finished && self.time_s >= sitter.blink_s {
                sitter.blink_s =
                    self.time_s + rng.range_f32(0.0, 1.0) + rng.range_f32(0.0, after_s);
                sitter.play("idle");
            }
        }
    }

    fn spark(&mut self, dt_s: f32, commands: &mut Commands, rng: &mut StickerRng, io: &MenuIo) {
        let Some(sparks) = self.props.as_mut().and_then(|p| p.sparks.as_mut()) else {
            return;
        };
        if sparks.visible {
            return;
        }
        self.spark_wait_s -= dt_s;
        if self.spark_wait_s > 0.0 {
            return;
        }
        // Any but the last one.
        let mut spark = rng.index(SPARKS - 1) + 1;
        if self.last_spark > 0 && spark >= self.last_spark {
            spark += 1;
        }
        self.last_spark = spark;
        if sparks.actor.play(&format!("spark {spark}")) {
            sparks.visible = true;
            let sound = format!("ui/mods/sounds/sparks/spark-{spark}.ogg");
            play(commands, io, &sound);
        } else {
            self.wait_for_spark(rng);
        }
    }

    fn black_out(&mut self, commands: &mut Commands) {
        self.stage = Stage::Blackout(0.0);
        for sitter in &mut self.sitters {
            sitter.set_fx(
                commands,
                MenuSpriteFx::default().with(SpriteFilter::PureColor { color: [1.0; 4] }),
            );
        }
        if let Some(props) = &mut self.props {
            for wire in props.wires() {
                wire.visible = false;
            }
        }
    }

    /// The light returns, with the new characters.
    fn restore(&mut self, commands: &mut Commands, io: &MenuIo, sinks: &mut Query<&mut AudioSink>) {
        self.stage = Stage::Aftermath(0.0);
        let next = std::mem::take(&mut self.next);
        let before = std::mem::replace(&mut self.sitters, next);
        let mut smoking = [false; 2];
        for ((index, sitter), old) in self.sitters.iter_mut().enumerate().zip(&before) {
            if sitter.has("crispy") && sitter.seat.owner == old.seat.owner {
                sitter.play("crispy");
                if let Some(smokes) = smoking.get_mut(index) {
                    *smokes = true;
                }
            } else {
                sitter.play("idle");
                sitter.held = index == 1;
            }
            if let Some(prop) = &mut sitter.prop {
                prop.visible = true;
            }
        }
        for prop in before.into_iter().filter_map(|sitter| sitter.prop) {
            prop.despawn(commands);
        }
        if let Some(props) = &mut self.props {
            for wire in props.wires() {
                wire.visible = true;
                wire.shaded = true;
            }
            if let Some(battery) = &mut props.battery {
                battery.actor.play("idle");
            }
            if let Some(cloud) = &mut props.cloud {
                cloud.visible = true;
                cloud.actor.play(WHOLE_TIMELINE);
                cloud.actor.playback.looped = false;
            }
            if let Some(sparks) = &mut props.sparks {
                sparks.actor.play("end");
            }
            for ((smoke, sitter), smokes) in props.smoke.iter_mut().zip(&self.sitters).zip(smoking)
            {
                if let Some(smoke) = smoke {
                    smoke.pos[0] += sitter.file.smoke_offsets[0];
                    smoke.pos[1] += sitter.file.smoke_offsets[1];
                    smoke.scale = sitter.file.smoke_scale;
                    smoke.visible = smokes && sitter.seat.id != EMPTY_CHAIR;
                }
            }
        }
        self.settle_wires();
        if smoking[0]
            && let Some(wires) = self.props.as_mut().and_then(|p| p.bottom_wires.as_mut())
        {
            wires.actor.play("end");
        }
        play(commands, io, "ui/mods/sounds/smoke-cloud.ogg");
        if let Some(sink) = self.shock_sound.and_then(|sound| sinks.get_mut(sound).ok())
            && let Err(err) = sink.try_seek(SHOCK_SOUND_END)
        {
            debug!("[ModMenu] cannot end the shock sound: {err:?}");
        }
    }

    pub(super) fn draw(&mut self, pieces: &mut PieceQuery) {
        for prop in self
            .props
            .iter_mut()
            .flat_map(Props::all)
            .chain(self.sitters.iter_mut().filter_map(|s| s.prop.as_mut()))
        {
            prop.draw(pieces);
        }
    }
}
