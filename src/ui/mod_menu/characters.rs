//! Who sits in the electric chairs (V-Slice `ModMenuCharacter`): the enabled mods can bring
//! their own `ui/mods/characters/mod-bf` and `mod-gf`.

use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::animations::BaseAnimationData;
use crate::core::missing_assets::report_user_file;
use crate::mods::ModRegistry;
use crate::ui::char_select::atlas::{SheetKind, SheetSource};
use crate::ui::char_select::labels;

const DIR: &str = "ui/mods/characters";
pub(crate) const PINHEAD: &str = "pinhead";
pub(crate) const EMPTY_CHAIR: &str = "empty-chair";

/// Whose art a chair shows. A character that stays with the same owner is burnt when the
/// shock ends; a new one arrives unharmed.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Owner {
    /// Boyfriend and Girlfriend of the base game.
    BaseGame,
    /// Mods are enabled, but none has a character: Pinhead or an empty chair.
    Nobody,
    /// Folder of the mod.
    Mod(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Seat {
    pub(crate) id: String,
    pub(crate) owner: Owner,
}

/// Boyfriend's and Girlfriend's chairs for the enabled mods, the ones that override the rest
/// first.
pub(crate) fn cast(mod_roots: &[PathBuf]) -> [Seat; 2] {
    let seat = |id: &str, owner: Owner| Seat {
        id: id.to_string(),
        owner,
    };
    if mod_roots.is_empty() {
        return ["bf", "gf"].map(|id| seat(id, Owner::BaseGame));
    }
    let found = ["mod-bf", "mod-gf"].map(|id| {
        mod_roots
            .iter()
            .find(|root| has_character(root, id))
            .map(|root| seat(id, Owner::Mod(root.clone())))
    });
    let alone = if found.iter().all(Option::is_none) {
        PINHEAD
    } else {
        EMPTY_CHAIR
    };
    found.map(|chair| chair.unwrap_or_else(|| seat(alone, Owner::Nobody)))
}

fn has_character(root: &Path, id: &str) -> bool {
    let dir = root.join(DIR);
    dir.join(id).join("Animation.json").is_file() || dir.join(format!("{id}.png")).is_file()
}

/// `ui/mods/characters/<id>.json`; every field is optional.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct CharacterFile {
    render_type: Option<String>,
    animations: Option<Vec<BaseAnimationData>>,
    atlas_settings: AtlasSettings,
    pub(crate) offsets: [f32; 2],
    pub(crate) scale: f32,
    /// Its art already has the wires over the chair.
    pub(crate) has_custom_wires: bool,
    /// Shorter wires in front of the chair.
    pub(crate) use_small_wire: bool,
    pub(crate) smoke_offsets: [f32; 2],
    pub(crate) smoke_scale: [f32; 2],
    starting_frame: StartingFrame,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct AtlasSettings {
    apply_stage_matrix: bool,
}

/// Frame the idle animation starts at when the menu opens, by chair.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct StartingFrame {
    bf: usize,
    gf: usize,
}

impl Default for CharacterFile {
    fn default() -> Self {
        Self {
            render_type: None,
            animations: None,
            atlas_settings: AtlasSettings::default(),
            offsets: [0.0; 2],
            scale: 0.7,
            has_custom_wires: false,
            use_small_wire: false,
            smoke_offsets: [0.0; 2],
            smoke_scale: [0.5; 2],
            starting_frame: StartingFrame::default(),
        }
    }
}

impl CharacterFile {
    /// The seat's file, or the defaults when it has none or it is broken.
    pub(crate) fn read(seat: &Seat, mods: &ModRegistry) -> Self {
        let rel = format!("{DIR}/{}.json", seat.id);
        let (raw, path) = match &seat.owner {
            Owner::Mod(root) => {
                let path = root.join(&rel);
                (std::fs::read_to_string(&path).ok(), path)
            }
            _ => (mods.read_to_string_merged(&rel).ok(), PathBuf::from(&rel)),
        };
        let Some(raw) = raw else {
            return Self::default();
        };
        serde_json::from_str(raw.trim_start_matches('\u{feff}')).unwrap_or_else(|err| {
            report_user_file(&path, format!("invalid mod menu character: {err}"));
            Self::default()
        })
    }

    pub(crate) fn stage_matrix(&self) -> bool {
        self.atlas_settings.apply_stage_matrix
    }

    pub(crate) fn starting_frame(&self, girlfriend: bool) -> usize {
        if girlfriend {
            self.starting_frame.gf
        } else {
            self.starting_frame.bf
        }
    }

    pub(crate) fn sheet(&self, seat: &Seat) -> SheetSource {
        SheetSource {
            kind: SheetKind::parse(self.render_type.as_deref()),
            animations: self.animations.clone().unwrap_or_else(|| {
                labels(&[
                    ("idle", "idle", false),
                    ("electrocuted", "electrocuted", true),
                    ("crispy", "crispy", false),
                    ("crispy-loop", "crispy loop", true),
                ])
            }),
            root: match &seat.owner {
                Owner::Mod(root) => Some(root.clone()),
                _ => None,
            },
            ..SheetSource::whole(&format!("{DIR}/{}", seat.id))
        }
    }
}
