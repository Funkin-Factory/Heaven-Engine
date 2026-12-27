//! Rules of the mod menu (V-Slice `ModListManager` and the navigation of `ModMenuState`),
//! without drawing: which mods are on, in what order, and what is selected.

use std::path::{Path, PathBuf};

use crate::mods::InstalledMod;

/// Card of the base game: always enabled, under every mod.
pub(crate) const BASE_GAME: usize = 0;

/// A mod as the menu shows it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Card {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) description: String,
    /// `None` for the base game.
    pub(crate) root: Option<PathBuf>,
    /// Ids of the mods it does not work without, and of the ones it uses when present.
    requires: Vec<String>,
    uses: Vec<String>,
    /// Why it cannot be enabled.
    pub(crate) problem: Option<String>,
}

impl Card {
    fn base_game() -> Self {
        Self {
            id: String::new(),
            title: "Base Game".to_string(),
            description: "Default game content".to_string(),
            root: None,
            requires: Vec::new(),
            uses: Vec::new(),
            problem: None,
        }
    }

    fn new(found: &InstalledMod, all: &[InstalledMod]) -> Self {
        let manifest = &found.manifest;
        let ids = |optional: bool| {
            manifest
                .dependencies
                .iter()
                .filter(|d| d.is_optional() == optional)
                .map(|d| crate::mods::manifest::sanitize_mod_id(d.mod_id()))
                .collect()
        };
        // Choices are kept by id, so of two mods with the same one only the first can be used.
        let taken = !found.enabled
            && all
                .iter()
                .take_while(|m| m.root != found.root)
                .chain(all.iter().filter(|m| m.enabled))
                .any(|m| m.problem.is_none() && m.manifest.id == manifest.id);
        Self {
            id: manifest.id.clone(),
            title: manifest.title.clone(),
            description: manifest.description.clone(),
            root: Some(found.root.clone()),
            requires: ids(false),
            uses: ids(true),
            problem: found
                .problem
                .clone()
                .or_else(|| taken.then(|| "Another mod has the same id".to_string())),
        }
    }
}

/// What is selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Focus {
    Disabled,
    Enabled,
    OpenFolder,
    Done,
    Back,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Dir {
    Up,
    Down,
    Left,
    Right,
}

impl Dir {
    /// In the order of [`crate::ui::char_select::MenuKeys`].
    pub(crate) const ALL: [Self; 4] = [Self::Up, Self::Down, Self::Left, Self::Right];
}

/// What a direction did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Moved {
    Nothing,
    Selection,
    /// The selected mod changed places.
    Mod,
    /// The selected mod cannot go further that way.
    Blocked,
}

/// What accepting did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Accepted {
    Nothing,
    /// Mods went to the other list.
    Toggled,
    /// The mod cannot be enabled.
    Denied,
    /// It needs a mod that is not installed (its id).
    Missing(String),
    Button(Focus),
}

/// The two lists. As in V-Slice they go from the bottom of the screen to the top, so a mod
/// overrides the ones before it.
#[derive(Debug, Clone)]
pub(crate) struct ModLists {
    pub(crate) cards: Vec<Card>,
    pub(crate) disabled: Vec<usize>,
    pub(crate) enabled: Vec<usize>,
    pub(crate) focus: Focus,
    /// Place in the focused list.
    row: usize,
    /// The back button returns to the column the player came from.
    from_left: bool,
}

impl ModLists {
    /// `active` has the folders of the enabled mods, the ones that override the rest last.
    pub(crate) fn new(installed: &[InstalledMod], active: &[&Path]) -> Self {
        let mut cards = vec![Card::base_game()];
        cards.extend(installed.iter().map(|found| Card::new(found, installed)));
        let mut enabled = vec![BASE_GAME];
        enabled.extend(active.iter().filter_map(|root| {
            cards
                .iter()
                .position(|c| c.root.as_deref() == Some(*root) && c.problem.is_none())
        }));
        // Reversed: the first one shows at the top.
        let disabled = (1..cards.len())
            .rev()
            .filter(|card| !enabled.contains(card))
            .collect();
        let mut lists = Self {
            cards,
            disabled,
            enabled,
            focus: Focus::Enabled,
            row: 0,
            from_left: false,
        };
        if !lists.disabled.is_empty() {
            lists.focus = Focus::Disabled;
            lists.from_left = true;
        }
        lists.row = lists.focused().map_or(0, |list| list.len() - 1);
        lists
    }

    fn list(&self, focus: Focus) -> Option<&Vec<usize>> {
        match focus {
            Focus::Disabled => Some(&self.disabled),
            Focus::Enabled => Some(&self.enabled),
            _ => None,
        }
    }

    fn focused(&self) -> Option<&Vec<usize>> {
        self.list(self.focus).filter(|list| !list.is_empty())
    }

    /// The selected card, when a list has the focus.
    pub(crate) fn selected(&self) -> Option<usize> {
        self.focused()?.get(self.row).copied()
    }

    /// Ids of the enabled mods, the ones that override the rest last.
    pub(crate) fn enabled_ids(&self) -> Vec<String> {
        self.ids(&self.enabled)
    }

    pub(crate) fn disabled_ids(&self) -> Vec<String> {
        self.ids(&self.disabled)
    }

    fn ids(&self, list: &[usize]) -> Vec<String> {
        list.iter()
            .filter(|card| **card != BASE_GAME)
            .filter_map(|card| self.cards.get(*card))
            .filter(|card| card.problem.is_none())
            .map(|card| card.id.clone())
            .collect()
    }

    /// Folders of the enabled mods from the top of the list to the bottom.
    pub(crate) fn enabled_roots(&self) -> Vec<PathBuf> {
        self.enabled
            .iter()
            .rev()
            .filter_map(|card| self.cards.get(*card)?.root.clone())
            .collect()
    }

    /// Takes in a new look at the mods folder; returns the cards that appeared, which start
    /// disabled at the top of their list.
    pub(crate) fn sync(&mut self, installed: &[InstalledMod]) -> Vec<usize> {
        let selected = self.selected();
        let cards = &self.cards;
        let exists = |card: &usize| {
            *card == BASE_GAME
                || cards
                    .get(*card)
                    .is_some_and(|c| installed.iter().any(|m| c.root.as_ref() == Some(&m.root)))
        };
        self.disabled.retain(exists);
        self.enabled.retain(exists);
        let mut added = Vec::new();
        for found in installed {
            let listed = self.disabled.iter().chain(&self.enabled).any(|card| {
                self.cards
                    .get(*card)
                    .is_some_and(|c| c.root.as_ref() == Some(&found.root))
            });
            if !listed {
                self.cards.push(Card::new(found, installed));
                let card = self.cards.len() - 1;
                self.disabled.push(card);
                added.push(card);
            }
        }
        if matches!(self.focus, Focus::Disabled | Focus::Enabled) {
            if self.focused().is_none() {
                self.focus = Focus::Enabled;
            }
            let list = self.focused().map_or(&[][..], Vec::as_slice);
            self.row = list
                .iter()
                .position(|card| Some(*card) == selected)
                .unwrap_or(list.len().saturating_sub(1));
        }
        added
    }

    fn find(&self, list: &[usize], id: &str) -> Option<usize> {
        list.iter().copied().find(|card| {
            self.cards
                .get(*card)
                .is_some_and(|c| *card != BASE_GAME && c.problem.is_none() && c.id == id)
        })
    }

    /// `card` after everything it needs that is still disabled.
    fn plan_enable(
        &self,
        card: usize,
        seen: &mut Vec<usize>,
        plan: &mut Vec<usize>,
    ) -> Result<(), String> {
        if seen.contains(&card) {
            return Ok(());
        }
        seen.push(card);
        for id in self.cards.get(card).map_or(&[][..], |c| &c.requires) {
            if self.find(&self.enabled, id).is_some() {
                continue;
            }
            let needed = self
                .find(&self.disabled, id)
                .ok_or_else(|| id.to_string())?;
            self.plan_enable(needed, seen, plan)?;
        }
        plan.push(card);
        Ok(())
    }

    /// `card` after every enabled mod that needs it.
    fn plan_disable(&self, card: usize, seen: &mut Vec<usize>, plan: &mut Vec<usize>) {
        if seen.contains(&card) {
            return;
        }
        seen.push(card);
        let Some(id) = self.cards.get(card).map(|c| &c.id) else {
            return;
        };
        for &other in &self.enabled {
            if self
                .cards
                .get(other)
                .is_some_and(|c| c.requires.contains(id))
            {
                self.plan_disable(other, seen, plan);
            }
        }
        plan.push(card);
    }

    fn enable(&mut self, card: usize) -> Accepted {
        let Some(found) = self.cards.get(card) else {
            return Accepted::Nothing;
        };
        if found.problem.is_some() {
            return Accepted::Denied;
        }
        let mut plan = Vec::new();
        if let Err(id) = self.plan_enable(card, &mut Vec::new(), &mut plan) {
            return Accepted::Missing(id);
        }
        // On top, or right under the first mod that uses it when present.
        let id = &found.id;
        let at = self
            .enabled
            .iter()
            .position(|other| self.cards.get(*other).is_some_and(|c| c.uses.contains(id)))
            .unwrap_or(self.enabled.len());
        self.disabled
            .retain(|other| *other == card || !plan.contains(other));
        let row = self.disabled.iter().position(|c| *c == card).unwrap_or(0);
        self.disabled.retain(|other| *other != card);
        self.enabled.splice(at..at, plan);
        if self.disabled.is_empty() {
            self.focus = Focus::Enabled;
            self.row = self.enabled.iter().position(|c| *c == card).unwrap_or(0);
        } else {
            self.row = row.min(self.disabled.len() - 1);
        }
        Accepted::Toggled
    }

    fn disable(&mut self, card: usize) -> Accepted {
        if card == BASE_GAME {
            return Accepted::Nothing;
        }
        let mut plan = Vec::new();
        self.plan_disable(card, &mut Vec::new(), &mut plan);
        self.enabled
            .retain(|other| *other == card || !plan.contains(other));
        let row = self.enabled.iter().position(|c| *c == card).unwrap_or(0);
        self.enabled.retain(|other| *other != card);
        self.disabled.extend(plan);
        // The base game is always there.
        self.row = row.min(self.enabled.len().saturating_sub(1));
        Accepted::Toggled
    }

    pub(crate) fn accept(&mut self) -> Accepted {
        match (self.focus, self.selected()) {
            (Focus::Disabled, Some(card)) => self.enable(card),
            (Focus::Enabled, Some(card)) => self.disable(card),
            (Focus::Disabled | Focus::Enabled, None) => Accepted::Nothing,
            (button, _) => Accepted::Button(button),
        }
    }

    /// One press of a direction, or its `repeat` while held; `carry` moves the selected mod
    /// instead of the selection.
    pub(crate) fn navigate(&mut self, dir: Dir, repeat: bool, carry: bool) -> Moved {
        let vertical = matches!(dir, Dir::Up | Dir::Down);
        if vertical && let Some(len) = self.focused().map(Vec::len) {
            if carry && self.focus == Focus::Enabled {
                return if repeat {
                    Moved::Nothing
                } else {
                    self.reorder(dir == Dir::Up)
                };
            }
            let next = if dir == Dir::Up {
                Some(self.row + 1).filter(|row| *row < len)
            } else {
                self.row.checked_sub(1)
            };
            if let Some(row) = next {
                self.row = row;
                return Moved::Selection;
            }
            if repeat {
                return Moved::Nothing;
            }
        }
        let target = self
            .targets(dir)
            .iter()
            .copied()
            .find(|focus| self.list(*focus).is_none_or(|list| !list.is_empty()));
        match target {
            Some(target) => {
                self.focus_on(target);
                Moved::Selection
            }
            None => Moved::Nothing,
        }
    }

    /// `getNavTargets`: where a direction leads, the first that can be selected.
    fn targets(&self, dir: Dir) -> &'static [Focus] {
        use Focus::{Back, Disabled, Done, Enabled, OpenFolder};
        match (self.focus, dir) {
            (Disabled | Enabled, Dir::Up) => &[Back],
            (Disabled, Dir::Down) => &[OpenFolder],
            (Disabled, Dir::Left) => &[Done],
            (Disabled, Dir::Right) => &[Enabled],
            (Enabled, Dir::Down) => &[Done],
            (Enabled, Dir::Left) => &[Disabled, OpenFolder],
            (Enabled, Dir::Right) => &[OpenFolder],
            (OpenFolder, Dir::Up) => &[Disabled, Enabled, Back],
            (OpenFolder | Done, Dir::Down) => &[Back],
            (OpenFolder, Dir::Left) => &[Enabled, Disabled],
            (OpenFolder, Dir::Right) => &[Done],
            (Done, Dir::Up) => &[Enabled, Disabled, Back],
            (Done, Dir::Left) => &[OpenFolder],
            (Done, Dir::Right) => &[Disabled, Enabled],
            (Back, Dir::Down) if self.from_left => &[Disabled, Enabled],
            (Back, Dir::Down) => &[Enabled, Disabled],
            (Back, Dir::Up) if self.from_left => &[OpenFolder, Done],
            (Back, Dir::Up) => &[Done, OpenFolder],
            (Back, Dir::Left | Dir::Right) => &[],
        }
    }

    fn focus_on(&mut self, target: Focus) {
        let from = self.focus;
        match target {
            Focus::Disabled | Focus::OpenFolder => self.from_left = true,
            Focus::Enabled | Focus::Done => self.from_left = false,
            Focus::Back => {}
        }
        if let Some(len) = self.list(target).map(Vec::len) {
            self.row = match from {
                // The one at the same height, or the bottom one.
                Focus::Disabled | Focus::Enabled => {
                    let from_len = self.list(from).map_or(0, Vec::len);
                    (self.row + len)
                        .checked_sub(from_len)
                        .filter(|row| *row < len)
                        .unwrap_or(0)
                }
                Focus::OpenFolder | Focus::Done => 0,
                Focus::Back => len.saturating_sub(1),
            };
        }
        self.focus = target;
    }

    fn reorder(&mut self, up: bool) -> Moved {
        let row = self.row;
        if self.selected().is_none_or(|card| card == BASE_GAME) {
            return Moved::Nothing;
        }
        let next = if up { row + 1 } else { row - 1 };
        let (Some(&card), Some(&other)) = (self.enabled.get(row), self.enabled.get(next)) else {
            return Moved::Blocked;
        };
        let (low, high) = if up { (card, other) } else { (other, card) };
        // The upper one must stay there when it needs or uses the lower one.
        let bound = match (self.cards.get(low), self.cards.get(high)) {
            (Some(low), Some(high)) => {
                high.requires.contains(&low.id) || high.uses.contains(&low.id)
            }
            _ => true,
        };
        if other == BASE_GAME || bound {
            return Moved::Blocked;
        }
        self.enabled.swap(row, next);
        self.row = next;
        Moved::Mod
    }
}

/// Seconds before a held direction repeats, and how fast that time runs: from the first speed
/// to the last, one more every second.
const REPEAT_DELAY_S: f32 = 0.6;
const REPEAT_SPEED: [f32; 2] = [2.5, 7.5];

/// A direction that repeats while it is held.
#[derive(Debug, Default)]
pub(crate) struct HeldDir {
    held: Option<usize>,
    left_s: f32,
    speed: f32,
}

impl HeldDir {
    fn hold(&mut self, dir: Option<usize>) {
        *self = Self {
            held: dir,
            left_s: REPEAT_DELAY_S,
            speed: REPEAT_SPEED[0],
        };
    }

    pub(crate) fn release(&mut self) {
        self.hold(None);
    }

    /// The direction to follow in this frame, and whether it is a repeat.
    pub(crate) fn update(
        &mut self,
        just: [bool; 4],
        held: [bool; 4],
        dt_s: f32,
    ) -> Option<(Dir, bool)> {
        if let Some((index, dir)) = (0..)
            .zip(Dir::ALL)
            .find(|(i, _)| just.get(*i) == Some(&true))
        {
            self.hold(Some(index));
            return Some((dir, false));
        }
        let index = self.held?;
        if held.get(index) != Some(&true) {
            self.hold(held.iter().position(|h| *h));
            return None;
        }
        self.left_s -= dt_s * self.speed;
        if self.speed < REPEAT_SPEED[1] {
            self.speed += dt_s;
        }
        if self.left_s > 0.0 {
            return None;
        }
        self.left_s = REPEAT_DELAY_S;
        Dir::ALL.get(index).map(|dir| (*dir, true))
    }
}
