# Replacing and patching game files

A mod can change skins, characters, stages, songs, menus or sounds without scripts, the way
V-Slice (Polymod) mods do. It only needs a `mod.toml` and the files it changes:

```
mods/neon-bf/
  mod.toml
  gameplay/characters/bf/boyfriend/spritemap1.png     same path as in assets/: replaces it
  _merge/gameplay/characters/dad/dad.json             changes some values of that JSON
  _append/ui/title/intro-text.txt                     adds to the end of that file
```

```toml
id = "neon-bf"
title = "Neon Boyfriend"
version = "1.0.0"
api_version = "0.1.0"
```

Paths are those of the engine's `assets/` folder, which are not V-Slice's
(`gameplay/characters/bf/`, not `shared/images/characters/bf/`): a V-Slice mod works after
moving its files.

## Replace a file

Put yours at the same path. Images, sounds, music, videos, fonts and JSON all work, and each file
is replaced on its own: a skin can bring only the `.png` of a character and use the game's
animations. In a texture atlas folder (`Animation.json`, `spritemap1.json`, `spritemap1.png`...)
you can also replace just one of them; keep every drawing where it is in the original image.

When several mods replace the same file, the highest one in the mod menu wins.

## Patch a JSON: `_merge/`

`_merge/<path of the JSON>` changes some values and leaves the rest, so several mods can change
the same file. It is a [JSON Patch](https://jsonpatch.com), as in V-Slice. This gives Daddy
Dearest another atlas, which the mod has in `gameplay/characters/neon-dad/`:

```json
[
  { "op": "replace", "path": "/assetPath", "value": "gameplay/characters/neon-dad" }
]
```

This one makes Pico play Bopeebo (`_merge/gameplay/songs/bopeebo/chart/meta.json`):

```json
[
  { "op": "replace", "path": "/base/characters/players/0", "value": "pico-playable" }
]
```

| `op` | Does | Needs |
| :--- | :--- | :--- |
| `replace` | Changes a value; adds the key if it is missing. | `path`, `value` |
| `add` | Adds a key, or inserts in a list (`/animations/0`; `/animations/-` at its end). | `path`, `value` |
| `remove` | Removes a value. | `path` |
| `move`, `copy` | Moves or copies a value. | `from`, `path` |
| `test` | Stops the patch if the value is not that one (`"inverse": true`: if it is). | `path`, `value` |

A path that starts with `$` is a JSONPath and can match several values, which avoids counting
positions: `$.animations[?(@.name=='idle')].prefix`, `$.animations[*].frameRate`. Supported:
`.key`, `['key']`, `[0]`, `[-1]`, `[*]` and filters with `==`, `!=` or only a field
(`[?(@.offsets)]`).

If one operation fails the whole patch is skipped and the orange panel says which and why. To make
parts independent, write a list of patches: `[[...], [...]]`. An empty list changes nothing.
A JSONPath matching no destinations fails the operation, including a move or a positive test.
An inverse test succeeds when nothing matches. A failed patch restores all earlier edits in
that patch, including individual wildcard matches. Independent patches keep their own results.
If no patch writes anything, the original bytes are kept so replays still recognize the chart.

For simple changes the file can also be an object with the fields to change, which only this
engine understands. Objects are merged and lists extended:

```json
{ "ownedChars": ["pico-neon"] }
```

## Add to a file: `_append/`

In a JSON object, each field of the `_append` file is added or replaces the whole field; a list is
extended. In a text file, the content goes at the end.

## Which files can be patched

The JSON of characters, stages, note skins, songs (`meta`, `notes`, `events`), Story Mode weeks,
playable characters, Freeplay albums and styles, sticker packs, dialogues and cutscenes. Sprite
sheets (`.xml`, `Animation.json`, `spritemap1.json`) are replaced whole.

The mods apply from the lowest to the highest in the mod menu, `_merge` before `_append` in each
one, always over the file of the highest mod that replaces it.
