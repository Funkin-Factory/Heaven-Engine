//! Mod menu: rules of the lists, the characters in the chairs and what the cards show.

use std::fs;
use std::path::{Path, PathBuf};

use crate::mods::ModRegistry;
use crate::ui::mod_menu::model::{Accepted, Dir, Focus, HeldDir, ModLists, Moved};
use crate::ui::mod_menu::*;

struct Mods {
    base: PathBuf,
}

impl Mods {
    /// Mods as `(folder and id, rest of the manifest)`.
    fn new(name: &str, mods: &[(&str, &str)]) -> Self {
        let base = std::env::temp_dir().join(format!("heaven-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("assets")).unwrap();
        fs::create_dir_all(base.join("mods")).unwrap();
        let made = Self { base };
        for (id, manifest) in mods {
            made.add(id, manifest);
        }
        made
    }

    fn add(&self, id: &str, manifest: &str) {
        fs::create_dir_all(self.root(id)).unwrap();
        let manifest = format!("id = \"{id}\"\n{manifest}");
        fs::write(self.root(id).join("mod.toml"), manifest).unwrap();
    }

    fn root(&self, id: &str) -> PathBuf {
        self.base.join("mods").join(id)
    }

    fn write(&self, id: &str, rel: &str, content: &str) {
        let path = self.root(id).join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn registry(&self) -> ModRegistry {
        ModRegistry::discover(self.base.join("assets"), self.base.join("mods"))
    }

    fn lists(&self) -> ModLists {
        let registry = self.registry();
        let active: Vec<&Path> = registry.mods.iter().map(|m| m.root.as_path()).collect();
        ModLists::new(&registry.installed_mods(), &active)
    }
}

impl Drop for Mods {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn selected(lists: &ModLists) -> &str {
    lists.selected().map_or("", |card| &lists.cards[card].title)
}

/// Moves the selection to the card with this id.
fn select(lists: &mut ModLists, id: &str) {
    let on = lists.enabled_ids().iter().any(|e| e == id);
    let wanted = if on { Focus::Enabled } else { Focus::Disabled };
    if lists.focus != wanted {
        lists.navigate(if on { Dir::Right } else { Dir::Left }, false, false);
    }
    assert_eq!(lists.focus, wanted);
    while lists.navigate(Dir::Up, true, false) == Moved::Selection {}
    while lists.cards[lists.selected().unwrap()].id != id {
        assert_eq!(lists.navigate(Dir::Down, true, false), Moved::Selection);
    }
}

const OFF: &str = "enabled = false";

#[test]
fn opens_with_the_registry_order_and_the_first_disabled_mod_selected() {
    let mods = Mods::new(
        "mod-menu-open",
        &[
            ("a", "priority = 2"),
            ("b", "priority = 1"),
            ("c", "enabled = false\ntitle = \"C\""),
            ("d", OFF),
        ],
    );
    let lists = mods.lists();
    assert_eq!(lists.enabled_ids(), ["b", "a"]);
    // From the bottom to the top of the screen.
    assert_eq!(lists.disabled_ids(), ["d", "c"]);
    assert_eq!((lists.focus, selected(&lists)), (Focus::Disabled, "C"));
    let base = lists.enabled[0];
    assert_eq!(lists.cards[base].title, "Base Game");
    assert_eq!(lists.enabled_roots(), [mods.root("a"), mods.root("b")]);
}

#[test]
fn enabling_a_mod_brings_what_it_needs_under_it() {
    let mods = Mods::new(
        "mod-menu-enable",
        &[
            ("on", ""),
            ("core", OFF),
            ("addon", "enabled = false\ndependencies = [\"core\"]"),
            ("other", OFF),
        ],
    );
    let mut lists = mods.lists();
    select(&mut lists, "addon");
    assert_eq!(lists.accept(), Accepted::Toggled);
    assert_eq!(lists.enabled_ids(), ["on", "core", "addon"]);
    assert_eq!(lists.disabled_ids(), ["other"]);
    assert_eq!(lists.focus, Focus::Disabled);
    // With nothing left to enable, the selection goes with the mod.
    lists.accept();
    assert_eq!(lists.focus, Focus::Enabled);
    assert_eq!(lists.cards[lists.selected().unwrap()].id, "other");
}

#[test]
fn disabling_a_mod_takes_the_ones_that_need_it() {
    let mods = Mods::new(
        "mod-menu-disable",
        &[
            ("core", "priority = 1"),
            ("addon", "priority = 2\ndependencies = [\"core\"]"),
            ("free", "priority = 3"),
        ],
    );
    let mut lists = mods.lists();
    select(&mut lists, "core");
    assert_eq!(lists.accept(), Accepted::Toggled);
    assert_eq!(lists.enabled_ids(), ["free"]);
    assert_eq!(lists.disabled_ids(), ["addon", "core"]);
    assert_eq!(lists.focus, Focus::Enabled);
}

#[test]
fn mods_that_cannot_work_stay_disabled() {
    let mods = Mods::new(
        "mod-menu-denied",
        &[
            ("lonely", "enabled = false\ndependencies = [\"absent\"]"),
            ("broken", "title = ["),
        ],
    );
    let mut lists = mods.lists();
    let before = lists.disabled.clone();
    select(&mut lists, "lonely");
    assert_eq!(lists.accept(), Accepted::Missing("absent".to_string()));
    select(&mut lists, "broken");
    assert_eq!(lists.accept(), Accepted::Denied);
    assert_eq!(lists.disabled, before);
    // The card has little room: it says what is wrong, not the path.
    let problem = lists
        .cards
        .iter()
        .find_map(|c| c.problem.as_deref())
        .unwrap();
    assert!(problem.starts_with("mod.toml: "), "{problem}");
    assert!(!problem.contains(mods.base.to_str().unwrap()), "{problem}");
    // A broken mod is not saved as the player's choice.
    assert_eq!(lists.disabled_ids(), ["lonely"]);
}

#[test]
fn mods_that_need_each_other_do_not_hang_the_menu() {
    let mods = Mods::new(
        "mod-menu-cycle",
        &[
            ("a", "enabled = false\ndependencies = [\"b\"]"),
            ("b", "enabled = false\ndependencies = [\"a\"]"),
        ],
    );
    let mut lists = mods.lists();
    lists.accept();
    assert_eq!(lists.enabled_ids().len(), 2);
    lists.accept();
    assert!(lists.enabled_ids().is_empty());
}

#[test]
fn the_base_game_can_neither_be_disabled_nor_moved() {
    let mods = Mods::new("mod-menu-base", &[("a", "")]);
    let mut lists = mods.lists();
    while lists.navigate(Dir::Down, true, false) == Moved::Selection {}
    assert_eq!(selected(&lists), "Base Game");
    assert_eq!(lists.accept(), Accepted::Nothing);
    assert_eq!(lists.navigate(Dir::Up, false, true), Moved::Nothing);
    assert_eq!(lists.enabled_ids(), ["a"]);
}

#[test]
fn control_moves_a_mod_but_not_under_what_it_needs() {
    let mods = Mods::new(
        "mod-menu-order",
        &[
            ("core", "priority = 1"),
            ("addon", "priority = 2\ndependencies = [\"core\"]"),
            ("free", "priority = 3"),
        ],
    );
    let mut lists = mods.lists();
    select(&mut lists, "free");
    assert_eq!(lists.navigate(Dir::Up, false, true), Moved::Blocked);
    assert_eq!(lists.navigate(Dir::Down, false, true), Moved::Mod);
    assert_eq!(lists.enabled_ids(), ["core", "free", "addon"]);
    assert_eq!(lists.navigate(Dir::Down, false, true), Moved::Mod);
    // Not under the base game.
    assert_eq!(lists.navigate(Dir::Down, false, true), Moved::Blocked);
    assert_eq!(lists.enabled_ids(), ["free", "core", "addon"]);
    select(&mut lists, "addon");
    assert_eq!(lists.navigate(Dir::Down, false, true), Moved::Blocked);
    select(&mut lists, "core");
    assert_eq!(lists.navigate(Dir::Up, false, true), Moved::Blocked);
    assert_eq!(lists.enabled_ids(), ["free", "core", "addon"]);
}

#[test]
fn directions_go_around_the_lists_and_the_buttons() {
    let mods = Mods::new("mod-menu-nav", &[("a", ""), ("b", ""), ("c", OFF)]);
    let mut lists = mods.lists();
    let mut go = |dir: Dir| {
        lists.navigate(dir, false, false);
        lists.focus
    };
    assert_eq!(go(Dir::Down), Focus::OpenFolder);
    assert_eq!(go(Dir::Right), Focus::Done);
    assert_eq!(go(Dir::Up), Focus::Enabled);
    assert_eq!(go(Dir::Left), Focus::Disabled);
    assert_eq!(go(Dir::Up), Focus::Back);
    // Back to the column it came from.
    assert_eq!(go(Dir::Down), Focus::Disabled);
    assert_eq!(go(Dir::Right), Focus::Enabled);
    // A held key stops at the end of a list.
    while lists.navigate(Dir::Down, true, false) == Moved::Selection {}
    assert_eq!(lists.focus, Focus::Enabled);
    // An empty list is skipped.
    select(&mut lists, "c");
    lists.accept();
    lists.navigate(Dir::Left, false, false);
    assert_eq!(lists.focus, Focus::OpenFolder);
}

#[test]
fn a_mod_copied_to_the_folder_appears_disabled_and_a_removed_one_goes() {
    let mods = Mods::new("mod-menu-sync", &[("a", ""), ("b", OFF)]);
    let mut lists = mods.lists();
    select(&mut lists, "b");
    mods.add("new", "");
    fs::remove_dir_all(mods.root("a")).unwrap();
    let added = lists.sync(&mods.registry().installed_mods());
    assert_eq!(added.len(), 1);
    assert_eq!(lists.enabled_ids(), Vec::<String>::new());
    assert_eq!(lists.disabled_ids(), ["b", "new"]);
    assert_eq!(lists.cards[lists.selected().unwrap()].id, "b");
    assert!(lists.sync(&mods.registry().installed_mods()).is_empty());
}

#[test]
fn a_held_direction_repeats_faster_and_faster() {
    let mut held = HeldDir::default();
    let up = [true, false, false, false];
    let none = [false; 4];
    assert_eq!(held.update(up, up, 0.016), Some((Dir::Up, false)));
    let mut times = Vec::new();
    for frame in 1..200 {
        if held.update(none, up, 0.02) == Some((Dir::Up, true)) {
            times.push(frame);
        }
    }
    assert!(times.len() > 4);
    assert!(times[1] - times[0] > times[times.len() - 1] - times[times.len() - 2]);
    assert_eq!(held.update(none, none, 1.0), None);
    assert_eq!(held.update(none, none, 1.0), None);
}

#[test]
fn the_enabled_mods_choose_who_sits_in_the_chairs() {
    let mods = Mods::new(
        "mod-menu-cast",
        &[("plain", ""), ("both", ""), ("sheet", "")],
    );
    let ids = |roots: &[PathBuf]| cast(roots).map(|seat| seat.id);
    assert_eq!(ids(&[]), ["bf", "gf"]);
    let plain = mods.root("plain");
    assert_eq!(ids(std::slice::from_ref(&plain)), [PINHEAD, PINHEAD]);
    // A mod with only one of them leaves the other chair empty.
    mods.write("both", "ui/mods/characters/mod-bf/Animation.json", "{}");
    let both = mods.root("both");
    assert_eq!(ids(&[plain.clone(), both.clone()]), ["mod-bf", EMPTY_CHAIR]);
    mods.write("both", "ui/mods/characters/mod-gf/Animation.json", "{}");
    // Sparrow and packer sheets are a single image; the first mod that has one wins.
    mods.write("sheet", "ui/mods/characters/mod-bf.png", "");
    let sheet = mods.root("sheet");
    let [bf, gf] = cast(&[plain, sheet.clone(), both.clone()]);
    assert_eq!(bf.owner, Owner::Mod(sheet));
    assert_eq!(gf.owner, Owner::Mod(both));
}

#[test]
fn character_files_are_optional_and_read_from_their_mod() {
    let mods = Mods::new("mod-menu-character", &[("m", OFF)]);
    mods.write("m", "ui/mods/characters/mod-bf/Animation.json", "{}");
    let registry = mods.registry();
    let [seat, _] = cast(&[mods.root("m")]);
    let file = CharacterFile::read(&seat, &registry);
    assert_eq!((file.scale, file.smoke_scale), (0.7, [0.5, 0.5]));
    assert_eq!(file.sheet(&seat).animations.len(), 4);
    mods.write(
        "m",
        "ui/mods/characters/mod-bf.json",
        r#"{"offsets":[3,-4],"useSmallWire":true,"startingFrame":{"bf":9},"later":1,
            "atlasSettings":{"applyStageMatrix":true},
            "animations":[{"name":"idle","prefix":"sit"}]}"#,
    );
    let file = CharacterFile::read(&seat, &registry);
    assert_eq!(file.offsets, [3.0, -4.0]);
    assert!(file.use_small_wire && !file.has_custom_wires && file.stage_matrix());
    assert_eq!(
        (file.starting_frame(false), file.starting_frame(true)),
        (9, 0)
    );
    assert_eq!(file.sheet(&seat).animations[0].prefix, "sit");
    mods.write("m", "ui/mods/characters/mod-bf.json", "{\"offsets\":1}");
    assert_eq!(CharacterFile::read(&seat, &registry).offsets, [0.0, 0.0]);
}

#[test]
fn cards_are_cut_at_the_edges_of_their_box() {
    let view = Some([100.0, 300.0]);
    assert_eq!(visible_rows(150.0, 96.0, view), Some((0.0, 96.0)));
    assert_eq!(visible_rows(80.0, 96.0, view), Some((20.0, 76.0)));
    assert_eq!(visible_rows(250.0, 96.0, view), Some((0.0, 50.0)));
    assert_eq!(visible_rows(4.0, 96.0, view), None);
    assert_eq!(visible_rows(300.0, 96.0, view), None);
    // One that flies to the other box is not cut.
    assert_eq!(visible_rows(4.0, 96.0, None), Some((0.0, 96.0)));
}

#[test]
fn signs_the_menu_font_lacks_come_from_another() {
    let runs = [(false, "QT"), (true, ":"), (false, " Rewired")];
    let runs = runs.map(|(other, run)| (other, run.to_string()));
    assert_eq!(font_runs("QT: Rewired"), runs);
    assert!(font_runs("").is_empty());
}

#[test]
fn lists_scroll_until_the_whole_card_shows() {
    let view_h = 400.0;
    assert_eq!(min_scroll(3, view_h), 0.0);
    let lowest = min_scroll(6, view_h);
    assert_eq!(lowest, view_h - CARD_Y - (5.0 * STRIDE + CARD_H));
    assert_eq!(scroll_to(0, 0.0, view_h), 0.0);
    // The last card ends at the bottom of the view, and the first one returns to the top.
    assert_eq!(scroll_to(5, 0.0, view_h), lowest);
    assert_eq!(scroll_to(0, lowest, view_h), 0.0);
}

#[test]
fn the_system_borrows_its_sprites_apart() {
    // Bevy panics on conflicting queries when the schedule is built, even if nothing runs.
    let mut app = bevy::app::App::new();
    app.add_plugins((bevy::MinimalPlugins, ModMenuPlugin));
    app.update();
}

#[test]
fn buttons_squash_and_pop_when_pressed() {
    assert_eq!(button_look(false, None), (0.65, 0));
    assert_eq!(button_look(true, None), (0.72, 1));
    assert_eq!(button_look(true, Some(0.0)), (0.61, 2));
    assert_eq!(button_look(true, Some(3.0 / 24.0)), (0.69, 1));
    assert_eq!(button_look(true, Some(7.0 / 24.0)), (0.65, 0));
}

#[test]
fn room_sounds_of_a_group_take_turns_and_the_rarest_plays_once() {
    let files = [
        "200_roar1.ogg",
        "200_roar2.ogg",
        "1_horse.ogg",
        "crispy.ogg",
        "sparks",
    ];
    let mut sounds = RoomSounds::new(files.map(String::from));
    assert_eq!(sounds.pick(0.9999).as_deref(), Some("1_horse.ogg"));
    assert_eq!(sounds.pick(0.0).as_deref(), Some("200_roar1.ogg"));
    assert_eq!(sounds.pick(0.0).as_deref(), Some("200_roar2.ogg"));
    // The horse is gone, and the roars start again.
    assert_eq!(sounds.pick(0.0).as_deref(), Some("200_roar1.ogg"));
    assert_eq!(sounds.pick(0.9999).as_deref(), Some("200_roar2.ogg"));
}

#[test]
fn applying_the_list_leaves_no_old_song_to_rate() {
    use crate::ui::freeplay::{FreeplayModel, FreeplayViewMode};
    use crate::ui::main_menu::{CapsuleLabel, FreeplaySongEntry, MainMenuState};

    let mut menu = MainMenuState {
        songs: vec![FreeplaySongEntry {
            id: "song-of-a-mod-now-off".to_string(),
            name: String::new(),
            difficulties: Vec::new(),
            variation: String::new(),
            color: String::new(),
            week_label: CapsuleLabel::default(),
            charts: Vec::new(),
            level_id: None,
        }],
        ..Default::default()
    };
    let mut freeplay = FreeplayModel::default();
    freeplay.view_mode = FreeplayViewMode::Genesis;
    freeplay.ratings_started = true;
    forget_songs(&mut menu, Some(&mut freeplay));
    // Freeplay rates the menu's songs as soon as there are any and it has not started yet.
    assert!(menu.songs.is_empty());
    assert!(!freeplay.ratings_started);
    assert!(freeplay.view_mode == FreeplayViewMode::Genesis);
}
