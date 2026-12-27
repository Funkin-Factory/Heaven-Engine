# Mod menu

Opened from the QuickPanel (hold `TAB`) or Options > Mods > Mod Menu. It is V-Slice's
`ModMenuState` (`preview/public-playtest`): disabled mods on the left, enabled ones on the right,
and two characters in electric chairs that a mod can replace.

| Key | Action |
| --- | --- |
| Arrows | Move the selection between cards, lists and buttons |
| Accept | Enable or disable the selected mod, or press the selected button |
| `Ctrl` + up / down | Move the selected enabled mod |
| Back | Leave without applying |

The mod at the top of the enabled list wins over the ones below; the base game is always last. A
mod is enabled together with the mods it needs, and disabled together with the ones that need it.
"Done" applies the list and restarts the game from the title screen. A folder copied to `mods/`
while the menu is open appears in the disabled list.

## `mods.json`

The list is saved to `mods.json` in the user data folder:

```json
{ "enabled": ["lowest", "highest"], "disabled": ["other"] }
```

- `enabled` goes from the lowest to the highest precedence, and replaces `priority` in `mod.toml`.
- A mod in neither list follows its `mod.toml` (`enabled`, `priority`).
- Without the file every mod follows its `mod.toml`. Delete it to go back to that.

## Icon

`_polymod_icon.png` or `icon.png` in the mod's folder (PNG).

## Characters in the chairs

Put them in `ui/mods/characters/` inside the mod: `mod-bf` for Boyfriend's chair (right) and
`mod-gf` for Girlfriend's (left).

| File | |
| --- | --- |
| `mod-bf/Animation.json` + spritemaps | Adobe Animate atlas (default) |
| `mod-bf.png` + `mod-bf.xml` / `.txt` | Sparrow or packer sheet, with `renderType` |
| `mod-bf.json` | Settings, optional |

Who sits there after pressing "Done" depends on the enabled mods, from the top of the list:

- the first mod with a character for a chair gets it, and each chair is decided on its own;
- if only one chair has a character, the other one is empty;
- if no enabled mod has any, two pinheads sit there;
- with no enabled mods, Boyfriend and Girlfriend do.

Fields of `mod-bf.json` (all optional):

| Field | Default | |
| --- | --- | --- |
| `renderType` | `"animateatlas"` | `"sparrow"`, `"multisparrow"` or `"packer"` for a sheet |
| `animations` | frame labels `idle`, `electrocuted`, `crispy`, `crispy loop` | Same format as gameplay characters. Names: `idle`, `electrocuted`, `crispy`, `crispy-loop` |
| `atlasSettings.applyStageMatrix` | `false` | Use the atlas's own position and scale |
| `offsets` | `[0, 0]` | Pixels from the chair |
| `scale` | `0.7` | |
| `hasCustomWires` | `false` | Boyfriend's chair: the art has its own wires, hide the menu's |
| `useSmallWire` | `false` | Boyfriend's chair: shorter wires |
| `smokeOffsets`, `smokeScale` | `[0, 0]`, `[0.5, 0.5]` | Smoke after the shock |
| `startingFrame.bf`, `startingFrame.gf` | `0` | First frame of `idle` in each chair, so that a shared idle is not in step |

`idle` plays while choosing, `electrocuted` during the shock, and `crispy` then `crispy-loop`
after it, only if the chair's character comes from the same mod as before the shock; a new one
starts with `idle`.

## Differences from V-Slice

- No drag and drop, zip files or one-click downloads: copy the mod's folder to `mods/`.
- Keyboard and gamepad only.
- Icons are PNG files.
