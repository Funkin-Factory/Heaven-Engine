# Heaven Engine Scripting API Guide (English)

> ¿Prefieres leer esto en español? Ve a [docs/SCRIPTING-API-ES.md](SCRIPTING-API-ES.md).

Welcome! Heaven Engine lets you script mods in **Rhai** (pure Rust, sandboxed, easy to get right) or **Lua** (LuaJIT, familiar if you've modded Psych Engine before, and several times faster when a script does heavy maths or big loops; for scripts that mostly call the engine both cost about the same). Both languages share the **exact same API**—every function and hook works identically in both.

## Quick setup

1. Pick one scripting language per mod in your `mod.toml`:
   ```toml
   id = "my-mod"
   title = "My Mod"
   scripting = "lua" # or "rhai"
   ```
2. Drop scripts in the right folder inside your mod:
   - `scripts/` — global scripts (run in every song; if they define menu hooks, they also run in menus).
   - `scripts/songs/<song-id>/` or `songs/<song-id>/` — song-specific scripts.
   - `scripts/stages/<stage-id>/`, `scripts/characters/<char-id>/`, `scripts/events/<name>/`, `scripts/notekinds/<kind>/` — scoped scripts.
3. **VS Code autocomplete for Lua:** drop [docs/heaven_api.lua](heaven_api.lua) into your workspace (or point Lua Language Server's `workspace.library` at `docs/`) to get instant hints for every function and hook.

### Good habits (saves you headaches)
- **One canonical API (no legacy aliases):** functions use `snake_case` with explicit verbs (`play_anim`, `set_shader`, `spawn_text`, `set_discord_presence`) and hooks use `snake_case` with the `on_` prefix (`on_create`, `on_update`, `on_beat`, `on_opp_hit`, `on_event`).
- **In Rhai, keep persistent state in `this`**: set it in `on_create` (`this.t = 0.0;`) and call helpers that need it as `this.helper()`. A top-level `let` is visible only inside the hooks themselves; a helper function that uses it fails with "Variable not found". Adding a number to a field you never set (`()`) is a type error.
- **Runaway scripts are stopped:** one hook or callback may run up to 1 million operations in Rhai or 250 ms in Lua (time spent waiting for the engine does not count); past that it fails with an error on screen instead of freezing the game.
- **Numbers in Rhai:** API functions accept both integers (`640`) and floats (`640.0`) automatically.
- **Units:** song times and offsets are in **milliseconds (`ms`)**, tween/timer durations are in **seconds (`s`)** (except `fx_tween`, which uses **beats**).
- **Errors on screen:** script errors (in songs) and game files that failed to load (in every screen, with the mod that owns them, or "not in the game or any mod" for a path nobody provides) appear in the orange panel in the top-left corner. Backspace hides it, Shift+S opens the full log. A song whose chart cannot be loaded stops the game with a "Missing game files" report instead.
- **Replays:** a finished song records the keys pressed (every key except pause, restart, volume, fullscreen, screenshot, debug keys and Tab), so `key_down`/`key_hit`/`key_up` and `on_key_press` mechanics play back. They replay faithfully when your scripts depend on the song time (`song_pos`, beats, steps) and the `random*` APIs (the generator restarts from the recorded seed); logic driven by the frame time (`dt`) or state kept across restarts can play out differently. If your mod's mechanics cannot be replayed, add `replayable = false` to `mod.toml`: songs that run its scripts record no replay and only keep the best score.
- **Freeplay rating:** the engine computes each difficulty's rating from its player notes (density, jacks, chords, notes pressed during holds; not BPM or scroll speed) on V-Slice's scale, rounded half up for display. Your chart cannot lower it. When mechanics, modcharts or visual obstacles make a difficulty harder than its notes, add to it in `chart/meta.json` with `"difficulties": { "hard": { "ratingBonus": 1.5 } }` (a number, 0 or more; anything else is shown in the error panel and ignored).
- **Notes on screen:** `"maxVisibleNotes": 300` in `chart/meta.json`, under `base` (every difficulty) or `difficulties.<id>` (wins over `base`), is the most notes drawn at once on **each strumline** (player and opponent count apart; a hold counts once). Only very dense charts need it: without the field there is no limit. Past the limit the nearest notes are drawn and the others appear, closer to the receptors, as those go away; they are still judged as usual, so a limit that is too low hides notes from the player. Above **500** the log warns that it is very high and says how many notes your chart really shows at once; with hot reload on (`--hot-reload`, always on in debug builds) the warning is also in the error panel. Must be a whole number, 1 or more; anything else is shown in the error panel and ignored.

---

## 1. Hooks & Custom Events

Define any of these functions in your script—the engine only calls the ones you actually declare.

| Hook | Event fields (`e`) | When it runs |
| :--- | :--- | :--- |
| `on_create()` | — | Script initialized for the song/scene. |
| `on_destroy()` | — | Song/scene tearing down. |
| `on_update(e)` | `e.elapsed` (or `e.dt`) | Every frame in PlayState (seconds). |
| `on_song_loaded()` | — | Chart, stage and characters finished loading. |
| `on_song_start()` | — | Countdown ended and music started. |
| `on_song_end()` | — | Song reached the end. |
| `on_beat(e)` / `on_step(e)` / `on_measure(e)` | `e.beat` / `e.step` / `e.measure` | Every beat, step, or measure. |
| `on_hit(e)` | `e.lane`, `e.kind`, `e.judgement`, `e.params` | Player hit a note. |
| `on_opp_hit(e)` | `e.lane`, `e.kind`, `e.params` | Opponent hit a note. Canceled, the opponent misses it: it goes by without lighting the receptor. |
| `on_miss(e)` | `e.lane`, `e.kind`, `e.params` | Player missed a note. |
| `on_ghost_miss(e)` / `on_hold_drop(e)` | `e.lane` (`on_hold_drop` also `e.params`) | Player ghost-tapped, or dropped a hold. |
| `on_event(e)` | `e.name`, `e.value` | Song chart event fired. |
| `on_pause()` / `on_resume()` / `on_game_over()` | — | Pause menu or Game Over triggered. |
| `on_retry()` | — | The song restarts (pause menu, reset key or Game Over), before the countdown. The HUD, its elements' opacity and the lanes are already back to what the scripts left in `on_create` / `on_song_loaded`, and tweens on lanes or on the HUD camera are cancelled. Hide what must stay hidden in those hooks or here: `on_song_start` runs only after the retry pause (0.5 s) and the countdown. |
| `on_game_over_confirm(e)` | `anim`, `delay` (writable) | Retry confirmed on the Game Over screen; cancelable. |
| `on_state_change_end(e)` | `e.state` (+ results fields on `"results"`) | Global menu script: a menu screen opened (`"character_select"` is the V-Slice Freeplay's character select, `"mods"` the mod menu). |
| `on_menu_update(e)` | `e.dt`, `e.state` | Global menu script: every frame on a menu. |
| `on_story_change(e)` | `e.level`, `e.difficulty` | Global menu script: Story Mode selection changed. |

- **Lua:** a hook is a global function of the script, however it is assigned: `function on_beat(e)`, `on_beat = other_function` or `_G["on_beat"] = …`, at any time; `on_beat = nil` removes it. On the menus a script only runs if its code names a menu hook, so write the name out instead of building it (`_G["on_" .. x]`). `on_create` does not run there: assign menu hooks at the top level or in another menu hook.
- **Note parameters:** `e.params` is a map of the note's V-Slice parameters by name (`p: [{"n": "cg5Sing", "v": 1}]` in a V-Slice note, read as `e.params.cg5Sing`), or an empty map. A chart note whose `p` is that list takes its side from `d` like V-Slice (0-3 player, 4-7 opponent) instead of `"pl"` / `"op"`. `notes()`, `add_note` and `on_note_spawn` carry them too.
- `emit(name)` / `emit(name, val)` — dispatches a custom hook (`fn <name>(e)` / `function <name>(e)`) across all active scripts, after the calling hook returns; `val` arrives as `e.value` (also `e.data`) and `name` as `e.name`.

---

## 2. Song, Conductor & Transport

- **Metadata & clock:** `song()`, `song_len()` (ms), `diff()`, `stage()`, `bpm()`, `time()` (ms), `step()`, `beat()`, `beat_f()` (fractional beat).
- **Transport:** `end_song()`, `restart_song()`, `pause_song()`, `resume_song()`, `seek(ms)`, `countdown(act)`, `load_song(id[, difficulty[, variation[, instrumental]]])` (switches to that song; `nil` skips an argument; an instrumental left out is kept when the song stays the same), `instrumental()` (the alternate instrumental playing, `""` for the chart's own), `exit_song([menu])` (back to `"main"` (default), `"story"` or `"freeplay"` behind the stickers, like the pause menu's Exit to Menu; nothing happens in a song launched from the command line).
- **Pause screen:** `set_pause_music_suffix(suffix)` plays `ui/pause/music/breakfast<suffix>/breakfast<suffix>.ogg` (V-Slice `PauseSubState.musicSuffix`, falling back to `breakfast`); without it the suffix comes from the player character (`-pico`, `-pixel`). `add_pause_credit(text)` adds a credit line under the artist (`"Arrangement: CheeseWithCake"`); both last until another song loads. `countdown("skip")` from `on_create` starts the song right after loading, with the receptors already shown (Psych's `skipCountdown`).
- **Story playlist:** `story_mode()`, `set_story_mode(b)`, `playlist()`, `set_playlist(arr)`, `campaign_score()`.
- **Cutscenes:** `cutscenes_enabled()` is `false` when the game runs with `--skip-cutscenes`; check it before cancelling `on_countdown_start` / `on_song_end` to play a cutscene. `play_video` and `start_dialogue` already finish at once under that flag.

---

## 3. Gameplay, Health, Score & Custom Judgements

- **Health:** `hp()`, `set_hp(v)`, `add_hp(d)` (health is `0.0..2.0`; `1.0` is middle).
- **Score & counters:** `score()`, `set_score(v)`, `add_score(d)`, `combo()`, `sicks()`, `goods()`, `bads()`, `shits()`, `misses()`, `acc()`, `rank()`.
- **Rules & flags:** `set_practice(b)`, `set_ghost_tap(b)`, `set_cutscene(b)`, `set_can_pause(b)`, `lock_keys(b)`.
- **Custom judgements:** `set_judgements(list)`, `reset_judgements()`, `judgement_count(name)`.
  Each tier is a map/table with `{ name, window, base, health, score, combo_break, splash }` (tightest `window` in ms wins).

**Example (Lua — health drain on opponent hit):**
```lua
function on_opp_hit()
    if hp() > 0.2 then
        add_hp(-0.025)
    end
end
```

**Example (Rhai — custom 6-tier judgement system):**
```rhai
fn on_create() {
    set_judgements([
        #{ name: "marvelous", window: 22.0, base: "sick", health: 0.04, score: 500, combo_break: false, splash: true },
        #{ name: "sick",      window: 45.0, base: "sick", health: 0.03, score: 350, combo_break: false, splash: true },
        #{ name: "good",      window: 90.0, base: "good", health: 0.01, score: 200, combo_break: false, splash: false },
        #{ name: "bad",       window: 135.0, base: "bad", health: -0.02, score: 100, combo_break: true, splash: false },
        #{ name: "shit",      window: 160.0, base: "shit", health: -0.05, score: 50, combo_break: true, splash: false }
    ]);
}
```

---

## 4. Characters & Animations

- `play_anim(target, name[, force])` — plays an animation on `"bf"`, `"dad"`, `"gf"` (or a character/prop id). `force` defaults to `true`; pass `false` if you don't want to restart an animation that's already playing. A forced animation on a character is not cut by notes until it finishes (V-Slice `playAnimation(..., ignoreOther)`); `play_sing` and note hits wait for it. For a dance played by hand on every beat pass `false`, so that notes can cut it.
- `play_anim_frame(target, name, frame[, force])` — jumps directly to a specific frame.
- `dance(target[, force])` — plays idle/bop dance (`force` defaults to `false`).
- `set_idle_suffix(target, suffix)` — the dance plays `idle<suffix>` or `danceLeft<suffix>` / `danceRight<suffix>`; sing animations are not affected (V-Slice `idleSuffix`; `char_suffix` changes both). `set_dance_alternate(target, alternate)` makes the character alternate `danceLeft` / `danceRight` (`true`) or play `idle` (`false`); `nil` (Rhai `()`) picks it again from whether it has `danceLeft` (V-Slice `shouldAlternate`). Both reset on retry.
- `pause_anim(target)` / `resume_anim(target)` — holds a character's or prop's current animation on its frame and lets it continue; playing another animation also releases it (Flixel `animation.curAnim.pause()`).
- **Characters & stage swap:** `char_pos(target)`, `char_flip(target, x, y)`, `set_atlas_symbol_frame(target, symbol, frame)` (`frame < 0` clears, a frame past the symbol's last one hides it), `swap_stage(stage_id)`.
- **Atlas attachments** (lip-sync mouths, tails, speakers drawn inside a character's Animate symbol): `char_attach_atlas(target, id, symbol, path[, hide_placeholder])` (`true` hides what the placeholder symbol draws itself, like a guide mouth), `char_attach_frame(target, id, frame)`, `char_attach_pose(target, id, x, y, angle[, scale | sx, sy])` (scale about the attachment's centre, kept when omitted), `char_attach_style(target, id, flip_x, alpha)`, `char_attach_vis(target, id, b)`.
- **Game Over customization:** `set_gameover_suffix(music[, sfx[, anim]])` picks `game-over<music>/` music, `loss-sfx<sfx>.ogg` (defaults to the music suffix) and `firstDeath<anim>`-style animations; `set_gameover_music(music[, confirm])` and `set_gameover_sound(sfx)` give explicit audio paths; `set_gameover_quote(path[, subtitles[, delay_s]])` plays a line on the next death only (call it from `on_game_over`): with the death loop over the lowered music, or `delay_s` seconds after the loop starts; `subtitles` names an `.srt`/`.lrc` file shown while it plays; `set_gameover_char(char_id)` shows another character on the screen; `set_gameover_bg(hex)` colors the backdrop (default black); `set_gameover_flash(hex[, dur])`; `set_gameover_can_exit(bool)`; `set_gameover_can_retry(bool)` holds the screen when confirm is pressed; `set_gameover_follow(false)` stops the screen's drift to the dying character and hands the camera to script camera calls and tweens (`focus_at`, `set_zoom`, `cam_bop`, `shake`, ...). On confirm, `on_game_over_confirm(e)` runs first: set `e.anim` (default `"deathConfirm"`) to play another confirm animation, `e.delay` for the seconds before the fade out (default from the retry music's length), or cancel it to keep the screen. Script props keep animating and moving (`prop_vel`) during the Game Over; the backdrop sits at `z` 400 and the dying character at 401, so put overlay props above 401. Settings persist across retries. Music and loss sounds are looked up under `gameplay/playable-characters/<owner>/game-over/`, then `bf`, dropping trailing `-segments` of the suffix until one exists.
- `preload_char(id)` / `preload_char([ids])` — preload in `on_create()` so mid-song swaps don't hitch!
- `swap_char(role, id)` — swaps `"player"` / `"opponent"` / `"spectator"` at runtime.

**Example (Lua — smooth mid-song character swap):**
```lua
function on_create()
    preload_char("pico")
end

function on_event(e)
    if e.name == "SwapToPico" then
        swap_char("opponent", "pico")
        play_anim("dad", "hey", true)
    end
end
```

---

## 5. Props, Sprites, Text & Subtitles

- **Props:** `spawn_sprite(id, path, x, y, z[, hud])`, `spawn_sparrow(id, path, x, y, z, anims[, hud, pixel])`, `prop_pos(id, x, y)`, `prop_scroll(id, sx, sy)`, `prop_flip(id, x, y)`, `prop_z(id, z)`, `prop_vel(id, vx, vy[, ax, ay])`, `prop_idle_suffix(id, suffix)`, `set_prop_clip(id, x, y, w, h)`, `clear_prop_clip(id)`. A world prop's `z` is a world z: the stage draws a V-Slice `zIndex` n at `-500 + n / 10`, so a prop between `zIndex` 100 and 200 takes a z between -490 and -480. Cameras draw z from -1000 to 1000 only: a prop outside that range (V-Slice's `zIndex` 99999 as a z, for example) is not drawn, and the engine logs a warning naming it.
- **Video props:** `spawn_video(id, path, x, y, z)` / `spawn_hud_video(id, path, x, y, z)` show a video file (`path` as given, else with `.mp4` or `.mkv`) as a 1280x720 prop centred on `x, y`, paused on its first frame, like V-Slice's `FunkinVideoSprite`; every prop function (`prop_pos`, `prop_scale`, `prop_alpha`, `prop_visible`, `prop_z`, `set_cam`, `tween`, `despawn`) works on it. `resume_video(id)` plays it, `pause_video(id)` pauses it, `seek_video(id, ms)` jumps (`seek_video(id, 0)` rewinds; playing or paused stays as it was). It shows the picture only, decoded by `ffmpeg` (blank without it), and stops on its own while the game is paused, in Game Over and while loading. `on_video_end(e)` runs with `e.id` when it ends, or at once when it is played but cannot be decoded. Start it hidden and paused in `on_create` so it is ready when needed: `spawn_hud_video("mid", "videos/cutscene", 640, 360, -10); prop_visible("mid", false);`, then `prop_visible("mid", true); resume_video("mid");` from `on_event`. On the HUD, the health bar is at z 10 and the receptors and notes at 12 to 14: a video played while the player has to hit notes needs a negative z.
- **Text:** `spawn_text(id, s, x, y, size, hex)`, `spawn_hud_text(id, s, x, y, size, hex)`, `set_text(id, s)`, `text_style(id, size, hex)`, `set_text_spans(id, [[s, hex], ...])` (the text in coloured parts, with the text's font and size at the call; `set_text` makes it one colour again; tweening the text's alpha fades the base colour only), `set_text_width(id, width_px[, align])` (breaks the lines at that width, like the `fieldWidth` of a `FlxText`; `0` for one line; `align` is `left`, `center` or `right`, the anchor's side when left out), `text_shadow(id, visible)` (the drop shadow that every text starts with).
- **Subtitles & Lyrics:** `subtitle_srt(path[, sync])`, `subtitle_lrc(path[, sync])`, `subtitle_load(path)`, `subtitle_config(map)`, `subtitle_style(tpl[, hl])`, `subtitle_colors(active_hex, inactive_hex)`, `subtitle_reset_config()`, `subtitle_clear()`.

**Example (Rhai — HUD warning banner that fades on beat):**
```rhai
fn on_create() {
    spawn_hud_text("warn", "WATCH OUT!", 640, 120, 40, "#FF3355");
    tween("warn", "alpha", 0.0, 0.0, "linear");
}

fn on_beat(e) {
    if e.beat % 4 == 0 {
        tween("warn", "alpha", 1.0, 0.0, "linear");
        tween("warn", "alpha", 0.0, 0.45, "quadOut");
    }
}
```

---

## 6. Camera & HUD

- **World camera:** `cam_zoom()`, `set_zoom(z)`, `zoom(z, s, ease)`, `pan_cam(x, y, s, ease)`, `cam_follow()`, `set_cam_follow(x, y)`, `cam_target_offset()`, `set_cam_target_offset(x, y)`, `reset_cam()`.
- **Camera & HUD flashes:** `hud_zoom()`, `hud_angle()`, `set_hud_angle(deg)`, `fade(hex, s, fade_in, hud)`, `flash(hex, s)`, `shake(intensity, s)`, `hud_shake(intensity, s)`, `overlay_shake(intensity, s)` (the overlay camera, where cutscenes are drawn).
- **HUD position and rest zoom:** `set_hud_pos(x, y)` / `hud_pos()` move the whole HUD by screen pixels (x right, y down, like Flixel's `camHUD.x/y`); `set_default_hud_zoom(z)` / `default_hud_zoom()` set the zoom the HUD settles back to after bops (V-Slice's `defaultHUDCameraZoom`). Tween them with `tween("cam", "hud_x" | "hud_y" | "default_hud_zoom", to, s, ease)`.
- **Secondary / Picture-in-Picture cameras:** `create_cam(id, x, y, w, h[, zoom, layer, order])`, `set_cam_viewport(id, x, y, w, h)`, `set_cam_pos_id(id, x, y)`, `set_cam_zoom_id(id, zoom)`, `set_cam_angle_id(id, deg)`, `destroy_cam(id)`. (Coordinates are logical `1280x720`, scaled automatically with the game.)
- **HUD elements & icons:** `hud_element_visible(name[, b])` (`healthBar`, `healthBarBG`, `scoreText`, `iconP1`, `iconP2`, `comboPopUps`), `set_hud_element_alpha(name, alpha[, s, ease])` / `hud_element_alpha(name)` (one element's opacity on top of the HUD fade, all but `comboPopUps`; a retry restores what the scripts left when the song loaded), `bar_colors(opp_hex, ply_hex)`, `set_icon(side, id)`, `icon_scale(side, s)`, `icon_bop(side, on)`.
- **Popups, grades & HUD bop:** `popup(judge, combo)` (`sick`, `good`, `bad`, `shit`, `miss`, or any name the popup skin has an image for in `ui.judgments`, such as `"dodged"`), `popups_vis(b)`, `popups_off(x, y)`, `popup_style("classic" | "pulse" | map)`, `set_rank_name(rank[, label])`, `set_grades(rules[, none])`, `set_clear_types(rules[, none])`, `grade()`, `clear_type()`, `set_hud_bop(amount)`, `reset_hud_bop()`, `botplay_text_pos(x, y[, align])`.

---

## 7. Notes, Strumlines, Modcharts & Scroll Velocity

- **Active notes:** `notes()`, `add_note(ms, dir, len_ms, kind[, params])`, `kill_note(id)`, `set_note(id, map)` (fields `time`, `dir`, `len`, `kind`, `scoreable`, `alpha`; `notes()` reports each note's `alpha` and `params`). `notes()` lists the notes near in time and, with scroll velocity, the later ones already in view; `on_note_incoming` runs once for each note, when it enters that list.
- **Strumlines & modcharts:** `lane_pos(lane, x, y)`, `lane_home(lane)` (`[x, y]` receptor centre before `lane_pos` offsets, in pixels from the centre of the screen: x 0 is the middle, not 640), `strum_anim(lane, state)`, `splash(lane)`, `strum_style(side, scale, spacing)`, `set_strum_alpha(side, alpha)`, `receptor_visible(lane, visible)` (the receptor alone: `lane_alpha`, `strum_visible` and `set_strum_alpha` also hide the notes of the lane), `vwoosh(side, in)`, `strum_bop(side, amount[, every_beats, duration_beats, ease])`, `holds_behind(side, behind)`.
- **Noteskins:** `noteskin(side)`, `set_noteskin(side, id)`, `popup_skin()`, `set_popup_skin(id)`, `preload_noteskin(id | [ids])`.
- **Scroll Velocity (SV):** `scroll_vel([side])`, `set_scroll_vel(v[, side])`, `add_scroll_vel(ms, v[, opts])`, `tween_scroll_vel(v, s[, ease, side])`, `set_scroll_velocities(list[, side])`, `scroll_teleport(d[, ms, side])`, `scroll_pos([ms, side])`, `clear_scroll_vel([side])`.

**Example (Rhai — gentle sine-wave modchart):**
```rhai
fn on_create() {
    this.t = 0.0;
}

fn on_update(e) {
    this.t += e.elapsed;
    for lane in 0..4 {
        let dy = sin_beat(1.0, 14.0) * (if lane % 2 == 0 { 1.0 } else { -1.0 });
        lane_pos(lane, 0.0, dy);
    }
}
```

### Modcharts (native modifiers)

StepMania / NotITG-style modifiers, evaluated by the engine every frame from a **beat timeline**: schedule the whole modchart in `on_create` and seeking, `--start-ms` and retries show exactly the same thing.

- `set_mod(name, value[, target])` / `ease_mod(name, value, beats, ease[, target])` — from the current beat.
- `set_mod_at(beat, name, value[, target])` / `ease_mod_at(beat, name, value, beats, ease[, target])` — at a song beat (fractional beats are fine).
- `get_mod(name[, target])` — this frame's value. `clear_mods([target])` removes every scheduled change.
- `target`: `"both"` (default), `"player"`, `"opponent"` or a lane number `0-7` (0-3 player, 4-7 opponent, like `lane_pos`). A lane target is a layer on top of the side value, like StepMania's per-column mods: it adds (`x` on lane 0 plus `x` on `"both"`), or multiplies for modifiers whose neutral is 1 (`scale`, `alpha`, …). `ease` is any tween ease name or `"instant"`. An ease starts from the value the modifier has when it begins.
- Changes made with `set_mod` / `ease_mod` while the song plays are dropped on retry (the script makes them again); the `_at` schedule is kept.

| Modifiers | Neutral | What they do |
| :--- | :--- | :--- |
| `x`, `y`, `z` | 0 | Offset in pixels (`z` points at the viewer: closer = bigger). |
| `angle` | 0 | Sprite rotation in degrees. |
| `rotate_x`, `rotate_y`, `rotate_z` | 0 | Rotate the whole strumline in 3D around its centre (degrees). |
| `fov` | 45 | Perspective field of view (degrees). |
| `reverse`, `centered` | 0 | Flip the scroll direction (0.5 = notes arrive flat) / move the receptors to the vertical centre. |
| `flip`, `invert` | 0 | Mirror the lanes / swap neighbouring lanes. |
| `scale`, `scale_x`, `scale_y`, `alpha` | 1 | Size and opacity multipliers. |
| `stealth`, `dark` | 0 | Hide the notes / the receptors. Like StepMania, fading notes (`stealth`, `hidden`, `sudden`) flash white on the way out: fully white at half, transparent only in the last half. |
| `hidden`, `sudden` (+ `hidden_offset`, `sudden_offset`) | 0 | Fade notes near / far from the receptors. |
| `confusion`, `dizzy`, `orient` | 0 | Spin (turns per beat), spin by distance, point notes along their path. |
| `drunk`, `tipsy` (+ `drunk_speed`, `tipsy_speed` = 1) | 0 | Sideways sway along the path / bobbing up and down. |
| `tornado`, `bumpy`, `wave`, `beat`, `zigzag`, `square`, `vibrate` | 0 | Path shapes: swing across lanes, in/out of the screen, speed waves, beat jolts, zigzag, square wave, jitter. |
| `path_angle` | 0 | Direction the notes come from (degrees). |
| `speed`, `boost`, `brake` | 1, 0, 0 | Scroll speed multiplier, speed up / slow down as notes approach. |

Notes, receptors, splashes, hold covers and holds (drawn as a bending strip) all follow the path. Sprites stay flat cards facing the screen: 3D rotations (around the strumline's current middle, `lane_pos` offsets included) move them and perspective sizes them; they are never squashed, mirrored or skewed. Hit timing never changes. A song without modifier events renders exactly as before.

**Example (Rhai):**
```rhai
fn on_create() {
    ease_mod_at(16, "drunk", 1.0, 4, "quadOut");
    ease_mod_at(32, "reverse", 1.0, 2, "quartInOut", "player");
    ease_mod_at(48, "rotate_x", 40, 4, "sineInOut");
    for b in 64..96 {
        set_mod_at(b, "tipsy", if b % 2 == 0 { 1.5 } else { -1.5 });
        ease_mod_at(b, "tipsy", 0.0, 1, "quartOut");
    }
    ease_mod_at(96, "stealth", 0.8, 2, "linear", "opponent");
}
```

---

## 8. Tweens & Timers

- `tween(target, prop, to, seconds, ease[, done_fn])` — smoothly animates `x`, `y`, `alpha`, `angle`, `scale`, etc. Common easings: `"linear"`, `"quadOut"`, `"quadInOut"`, `"cubicOut"`, `"expoOut"`, `"elasticOut"`, `"backOut"`.
- `after(seconds, fn_name[, arg])` — runs a callback once after `seconds`.
- `every(seconds, fn_name, count[, arg])` — repeats a callback `count` times.

---

## 9. Shaders & Built-in Sprite Filters

You don't need to write boilerplate shader setup—just point `set_shader` at a `.wgsl`, `.wesl`, or OpenFL/Flixel `.frag` / `.glsl` file and the engine compiles and caches it for you.

- **Custom shaders:** `set_shader(target, path)`, `set_shader_val(target, uniform_name, value)`, `set_shader_vec(target, uniform_name, ...)`, `set_shader_tex(target, path)` (second texture), `set_blend(target, mode)`, `clear_shader(target)`, `copy_shader(from, to)` (gives `to` the built-in shader `from` has now, such as `set_drop_shadow` or `set_adjust_color`, or removes `to`'s when `from` has none; custom shaders are not copied). `difference`, `overlay`, `hardlight` and `add` read what is behind the prop and work on stage, HUD and overlay props, four at a time on each camera; on the HUD and overlay cameras they blend with everything that camera has drawn, also what is above the prop. Texture atlas props (Animate) are made of many sprites and use the closest simple blend instead: `screen`, or `add`.
- **Camera post-process shaders:** `set_cam_shader(cam, path)`, `set_cam_shader_val(cam, uniform_name, value)`, `set_cam_shader_vec(cam, uniform_name, x, y[, z, w])`, `clear_cam_shader([cam])` — `cam` can be `"game"`, `"hud"`, `"overlay"`, `"all"`, or a named sub-camera id. Supports WGSL/WESL and OpenFL GLSL (`.frag`).
- **Built-in sprite filters (no shader file needed!):**
  - `set_grayscale(target[, amount])`
  - `set_hsv(target, hue, sat, val)`
  - `set_mosaic(target, w[, h])`
  - `set_gaussian_blur(target[, amount])`
  - `set_inverse_dots(target[, amount])`

**Example (Lua — dramatic grayscale + blur on event):**
```lua
function on_event(e)
    if e.name == "Flashback" then
        set_grayscale("stage", 1.0)
        set_gaussian_blur("stage", 1.5)
    elseif e.name == "FlashbackEnd" then
        clear_shader("stage")
    end
end
```

---

## 10. Audio, Native DSP Effects & Visualizer

Heaven Engine has a built-in native DSP rack you can attach to **mix buses** (`master`, `music`, `sfx`, `ui`, or custom buses), **song stems** (`stem:inst`, `stem:player`, `stem:opponent`, `stem:spectator`, `stem:shared`), and **script sounds** (`snd:<tag>`).

- **Playback:** `play_snd(tag, path[, vol, loop, pitch, start_ms])`, `stop_snd(tag)`, `pause_snd(tag)`, `snd_vol(tag, v)`, `snd_position(tag)` (ms it has played, `0` when it is not playing). `start_ms` starts the sound part way through.
- **Controller vibration:** `vibrate(s[, amplitude])` rumbles the active controller for `s` seconds (amplitude 0..1, default 1, times the haptics intensity preference). It only runs when the haptics preference is "All".
- **Effects & buses:** `fx_add(target, name, kind)`, `fx_set(name, param, v)`, `fx_tween(name, param, v, beats[, ease])`, `fx_bypass(name, on)`, `fx_remove(name)`, `fx_clear(target)`, `audio_pan(target, pan)`, `bus_create(name)`, `bus_volume(name, v)`, `snd_bus(tag, bus)`.
  - Built-in kinds: `lowpass`, `highpass`, `bandpass`, `notch`, `peak`, `lowshelf`, `highshelf`, `delay`, `reverb`, `drive`, `bitcrush`, `gain`, `limiter`, `script:<id>` (custom DSP in `effects/<id>.rhai|.lua`), or `wasm:<id>` (a WebAssembly module in `effects/<id>.wasm`, see below).
  - WebAssembly effects run inside the mixer with no added delay. The module imports nothing and exports `memory`, `buffer() -> i32` (address of a buffer of 2048 interleaved `f32` samples), `process(frames: i32, channels: i32)` (in place; called once with 0 frames at load), and optionally `init(rate: f32)` and `set_param(index: i32, value: f32)`. Parameters are declared in `effects/<id>.json` as `{ "params": [["name", min, max, default], ...] }`; the index is the declaration order. Memory is capped at 4 MiB and each block has an instruction budget (400 per frame); a module that exceeds it or traps is disabled, plays dry and is reported.
- **Live audio analysis (gameplay):** `audio_bands(src, count[, min_hz, max_hz])`, `audio_level(src)`, `audio_bars(src, count[, db_range, max_step_per_s])`.

**Example (Lua — underwater lowpass sweep over 4 beats):**
```lua
function on_event(e)
    if e.name == "Underwater" then
        fx_add("stem:inst", "underwater", "lowpass")
        fx_tween("underwater", "cutoff", 600, 4, "quadOut")
    elseif e.name == "Surface" then
        fx_tween("underwater", "cutoff", 18000, 2, "quadIn")
    end
end
```

---

## 11. Cutscenes

- `start_cutscene(id | map)` — starts a cutscene timeline from `gameplay/cutscenes/<id>.json` or an inline map.
- `skip_cutscene()`, `cutscene_id()`.
- Related hooks: `on_cutscene_start`, `on_cutscene_step`, `on_cutscene_end`, `on_cutscene_skip`.

---

## 12. Menus, Results & Discord Rich Presence

- **Menus (global scripts with menu hooks):** `menu_state()`, `story_level()`, `story_diff()`, `story_variation()`, `set_story_diff_image([level, diff,] path)`, `set_story_level_name(level_id, name)`, `set_story_level_songs(level_id, songs)`, `set_story_level_tracks(level_id, names)` (the names listed under "TRACKS", the playlist unchanged, like V-Slice `Level.getSongDisplayNames`; `[]` clears), `set_story_level_title(level_id, path)`, `set_story_level_bg(level_id, hex)`, `set_story_level_prop(level_id, index, asset_path)`, `set_story_level_variations(level_id, variations)`, `set_story_selector_arrows(level_id, atlas_path, idle_prefix, toggle_prefix)`, `set_story_variation_nametag(level_id, variation, asset_path, sx, sy, ox, oy)`, `set_freeplay_locked(song_id, locked)`, `set_freeplay_new(song_id, is_new[, difficulty])` (V-Slice's NEW tag on the capsule), `set_freeplay_order(song_id, priority)`, `set_story_level_order(level_id, priority)` (Story Mode order: lower first, `0` by default, ties keep the usual order; call it from `on_create` or a menu hook; the list is sorted again on the main menu, before Story Mode opens), `set_freeplay_view(view)`, `set_freeplay_style(style_id)`, `set_freeplay_bg(path)`, `set_freeplay_backing_color(hex)`, `set_freeplay_hidden(song_id, hidden)`, `set_freeplay_text(slot, text)`, `load_song(song[, difficulty[, variation[, instrumental]]])` (starts that song like a Freeplay pick, with the confirm flash; a difficulty left out is the one Freeplay has selected), `spawn_freeplay_sprite(tag, path[, x, y[, scale[, z]]])`, `set_title_bg(path[, scale])`, `add_intro_texts(pairs)`, `set_intro_texts(pairs)` (only these; `[]` restores the game's), `set_title_logo(path[, x, y[, prefix]])`, `set_title_dancer(path[, x, y[, prefix]])`, `add_attract_video(path)`, `add_credits_entry(header[, lines])`, `set_menu_input(enabled)`, `fade_menu_music(volume, duration_s)`, `watermark_text([side])`, `set_watermark_text([side,] text)`, `set_menu_bg(path[, scale])`, `set_menu_flash_bg(path[, scale])`.
- **Freeplay hooks (global menu scripts):** `on_freeplay_open(e)` (`e.character`), `on_freeplay_select(e)` (`e.song`, `e.difficulty`, `e.variation`, `e.character`, `e.level`: the story level the song is listed under, `""` for none, `e.random`: the Random capsule, with an empty `e.song`), `on_freeplay_instrumentals(e)`, `on_freeplay_confirm(e)` (cancelable via `e.cancel()`; also `e.level`, `e.random` and `e.instrumental`), `on_freeplay_locked(e)` (the player accepted a locked song; cancel it to answer with your own sound instead of the game's), `on_freeplay_close(e)`. `set_freeplay_text` accepts slots `"title"`, `"ost"`, `"hint"` (empty by default, drawn bottom-left), `"capsule:<song_id>"`, `"week:<song_id>"` (the small week label under the capsule's title, e.g. to change it by character as V-Slice's `Level.getCapsuleTitle` can), `"rating:<song_id>"` or `"rating:<song_id>:<difficulty>"` (text such as `"??"` in place of that chart's rating: capsule digits, stars and exact rating; `difficulty` is the engine id, e.g. `erect` or `pico-hard`), `"card:1"` to `"card:3"` (the backing card's scrolling texts, the playable character's `text1`–`text3`) and `"instrumental"` (the instrumental selector's label, `INSTRUMENTAL` by default); the `rating`, `card` and `instrumental` slots update live. `set_freeplay_image(slot, path[, x, y])` draws an image instead: slot `"rating:<song_id>[:<difficulty>]"` replaces each of the capsule's two rating digits (centred on it, at the digits' scale; it goes before a `rating` text) and `"stars:<song_id>[:<difficulty>]"` the stars, flames and exact rating (its top-left at the stars' own, 950, 209). `x, y` move it right and down; a Sparrow `.xml` next to the image cuts it to its first frame. It updates live. Pass `""` as text to restore a slot, or as path to `set_freeplay_image`, `spawn_freeplay_sprite` or `set_freeplay_bg` to clear.
- **Alternate instrumentals:** a chart lists them in `chart/meta.json` as `audio.altInstrumentals` (in `base` or a difficulty), each id mapping to stems shaped like `audio.instrumental`: `"altInstrumentals": {"legacy": {"inst": {"file": "Inst-legacy.ogg"}}}` (V-Slice's `playData.characters.altInstrumentals`). Confirming such a chart in Freeplay runs `on_freeplay_instrumentals(e)` (`e.song`, `e.difficulty`, `e.variation`, `e.character`, `e.level`, and `e.instrumentals`: `""` for the chart's own, then its alternates), which scripts may replace with another array of ids or `{id, name}` maps, as V-Slice mods override `Song.listAltInstrumentalIds` (assign a new array; changing it in place is not seen). With more than one entry the selector opens (left/right to change, accept to play, back to close; names are the ids in title case, `Default` for `""`, unless a map gives one); with one entry it plays without asking. `on_freeplay_confirm(e)` then runs with the choice in `e.instrumental`: cancel it and call `load_song(...)` to start another chart, variation or song instead. In the song, `instrumental()` returns the choice; it is kept on retries.
- **Sprites, texts and sounds on the menus:** the prop, text, tween, timer and sound functions of the songs also work in the menu hooks (`spawn_hud_sprite`, `spawn_sparrow`, `spawn_hud_text`, `tween`, `play_snd`, ...), and so do `key_hit`, `ctrl_hit` and the rest of the input ones. Menus have one camera: positions are always screen pixels, and `z` places a sprite between the menu's parts (title 1-5, Story Mode 30-37, Freeplay 25-60, options 30-34). When the screen changes, spawned objects are removed and their tweens are canceled. Global script timers continue across menu screens. The input lock also covers Back and Accept on the title screen and resets the idle video countdown. Script videos play in songs only. For a popup, call `set_menu_input(false)`, read `ctrl_hit("ACCEPT")` yourself and give the input back with `set_menu_input(true)`; the key that opened it is still down that frame, so ignore it for the first moments.
- **Title sprites:** `set_title_logo` and `set_title_dancer` take a Sparrow sheet and loop its animation starting with `prefix` (all its frames when left out) with its top-left corner at `x, y` (the game's place when left out). An empty path restores the game's.
- **Attract videos:** left alone for 37.5 s, the title plays a video, as V-Slice does; `add_attract_video` puts yours before the game's. Holding accept for 1.5 s skips it. They need ffmpeg.
- **Player info (menus and songs):** `is_favorite(song)` tells whether the song is a Freeplay favorite. `control_key(control)` is the name of the main key bound to a control (`"ACCEPT"`, `"BACK"`, `"FREEPLAY_LEFT"`, ...), `""` when it has none.
- **Save progress (menus and songs):** `song_beaten(song[, difficulties[, variation]])` and `level_beaten(level[, difficulties[, variation]])` are V-Slice's `Save.hasBeatenSong` / `hasBeatenLevel`: `true` when the save has a positive score for any of `difficulties` (a name or an array; `nil` or left out for `easy`, `normal` and `hard`) of `variation` (left out for the default one). Use them to lock songs, difficulties or instrumentals until something is cleared.
- **Date:** `date()` returns the local date and time as a map: `year`, `month` (1–12), `day`, `hour`, `minute`, `second`, `weekday` (0 = Sunday), for dated events such as April Fools' songs.
- **Results screen:** `set_sticker_pack(id)` (also used when the song is left without results), `set_results_character(id)`, `skip_results([skip])`.
- **Discord RPC (menus & gameplay):**
  - `set_discord_presence(details[, state, large_image, large_text, small_image, small_text])`
  - `clear_discord_presence()`
  - See [docs/DISCORD-RPC.md](DISCORD-RPC.md) for `mod.toml` `discord_app_id` and album covers.
- **Window title (menus & gameplay):** `window_title()`, `set_window_title(text)` (V-Slice's `WindowUtil.setWindowTitle`) and `clear_window_title()`, see below.

The left watermark always starts with the engine's name, version and notice. What a script sets with `set_watermark_text` is shown under them as a separate paragraph, so it never replaces or mixes with the engine's text. `watermark_text()` starts with the engine name until a script replaces it; adding lines to it (`watermark_text() + "\nMy mod"`) shows only the added lines in the mod paragraph and lets several mods add theirs.

**Example (Lua — custom menu watermark + Discord status):**
```lua
function on_state_change_end(e)
    if e.state == "main_menu" then
        set_watermark_text("left", "My Cool Mod v1.0")
        set_discord_presence("Browsing My Cool Mod", "Main Menu")
    end
end
```

### Window title

`set_window_title(text)` shows any text in the title bar of the game window, from any hook of a song or menu script. `clear_window_title()` restores the engine's own and `window_title()` returns the one in use, the engine's included. You can set it every frame: the window is only updated when the text changes. Avoid a text that is different in every frame, such as the time in milliseconds or the score during a hold note: each change took about 0.5 ms on Windows, and `on_beat` is usually often enough.

- **Text:** one line of 256 characters at most, in any language, emojis included. A longer text is cut and ends in `…`; line breaks, tabs and control characters become a space. An empty text is the same as `clear_window_title()`.
- **In a song**, the title lasts until the song is left or another one loads, or the scripts are reloaded. A restart brings back what the scripts left in `on_create` / `on_song_loaded`: the engine's title if they did not set one.
- **In the menus**, it stays from one screen to the next until a script changes it, and is hidden during songs. Applying a new list of mods in the mod menu removes it.
- **Several mods** share one title: the last call wins, and `clear_window_title()` also removes what another mod set. To add to the current title, read it once: adding to `window_title()` in every frame makes it grow.
- The title is not visible in fullscreen, except in the taskbar and when switching windows. The desktop decides how much of a long one it shows. On GNOME with Wayland the title bar is drawn with the system font alone, so characters it lacks, such as Japanese or emojis, may appear as boxes there.

**Example (Rhai — song and score, a warning during an event):**
```rhai
fn on_create() { this.warning = false; }

fn on_beat(e) {
    if !this.warning { set_window_title(song() + " | Score: " + score().to_int()); }
}

fn on_event(e) {
    if e.name == "BossAttack" {
        this.warning = true;
        set_window_title("WATCH OUT!");
        after(2.0, "end_warning");
    }
}

fn end_warning() { this.warning = false; }
```

**Example (Lua — a menu with its own title, added to the engine's):**
```lua
local engine_title

function on_state_change_end(e)
    engine_title = engine_title or window_title()
    if e.state == "freeplay" then
        set_window_title(engine_title .. " | My Cool Mod: pick a song")
    else
        clear_window_title()
    end
end
```

`window_title_columns(char)` returns how many copies of a character fit in the title bar now, for titles that fill it, such as a character that crosses it. On another player's computer the window, its scale and the font may be others, so do not write a fixed number.

- **On Windows** it is measured: the buttons and the font of the bar, for any character. **On Linux** (X11 and Wayland) it is a low estimate from the width of the window, because the desktop draws the bar and does not say how much room it leaves: expect some space to be left over, and a desktop with a very large font may still cut the title.
- **In fullscreen**, or in a window without a title bar, it returns `nil` in Lua and `()` in Rhai. In a very narrow window it returns `0`.
- **Leave a margin of 10 %**, and **fill with a single character**: the font is not monospaced, so 100 `W` take almost four times as much as 100 `i`. The spaces at the start and end of a title are removed, so they do not work as filling.
- **Ask in every step** instead of keeping the number: the player can resize or maximize the window. It is cheap, because it is only calculated again when the window or the character changes.
- A text of several characters, such as `"=-"` or an emoji made of several, counts as one piece: it returns how many copies of the whole text fit. An empty text, or one with line breaks or control characters, is a script error.
- It never returns more than a title can have: 256 characters, or 254 on Windows, which draws no more (an emoji counts as two there).

**Example (Rhai — a character that crosses the title bar):**
```rhai
fn on_create() { this.at = 0; }

fn on_step(e) {
    let fit = window_title_columns("=");
    if fit == () { return; }        // fullscreen: there is no title bar
    let cells = fit * 9 / 10;       // 10 % of margin
    if cells < 2 { return; }
    this.at = (this.at + 1) % cells;
    let bar = "";
    bar.pad(this.at, '=');
    bar += ">";
    bar.pad(cells, '=');
    set_window_title(bar);
}
```

---

## 13. Input, VFS, Storage, Preferences & Utilities

- **Input & screen:** `key_down(k)`, `key_hit(k)`, `ctrl_down(c)`, `ctrl_hit(c)`, `screen_size()`, `screenshot([name])`. `key_down`/`key_hit`/`key_up` also take an array of key names and are true when any of them matches, so `key_hit(mod_pref("dodge"))` checks a mod key binding.
- **Sandboxed VFS & JSON:** `file_exists(p)`, `dir_exists(p)`, `ls(p)`, `read_file(p)`, `read_merged(p)`, `from_json(s)`, `to_json(v)`.
- **Persistent mod save store:** `save_get(k)`, `save_set(k, v)`, `save_del(k)`, `save_keys()`, `save_flush()`, `global_set(k, v)`.
- **User & mod preferences:** `pref(k)`, `pref_saved(k)`, `pref_override(k, v)`, `pref_set(k, v[, save])`, `pref_clear_override(k)`, `mod_pref_register(k, def)`, `mod_pref_key(k, label, desc, default)`, `mod_pref(k)`, `mod_pref_set(k, v[, save])`.
- **Mod options page:** each mod's preferences (`mod_pref_checkbox`, `mod_pref_number`, `mod_pref_percentage`, `mod_pref_enum`, `mod_pref_register`) get their own Options tab, titled with the mod's `title` and showing its `version` above the panel, in registration order. Enum choices can be plain values or `{id, name}` maps: `id` is stored and returned by `mod_pref`, `name` is what the menu shows (`mod_pref_enum("lang", "Language", "", [#{ id: "english", name: "English" }, #{ id: "spanish", name: "Spanish" }], "english")`).
- **Mod key bindings:** `mod_pref_key("dodge", "Dodge", "Dodge the saw", "Space")` (or `["Space", "Shift"]`; `mod_pref_register` also takes `type: "key"`) declares a key the player rebinds under Options > Controls, like the note keys: [Enter] primary, [Right] alternate, [Backspace] clears the alternate. Its value is `[primary, alternate]` key names (`""` unbound), saved with the other mod preferences; check it with `key_hit(mod_pref("dodge"))` and show it with `mod_pref("dodge")[0]`. Declare it in a global script's `on_create` so it is listed from the main menu.
- **Math & debug:** `lerp(a, b, t)`, `clamp(v, lo, hi)`, `remap(v, a1, a2, b1, b2)`, `sin_beat(mult, amp)`, `cos_beat(mult, amp)`, `rand()`, `log(msg)`, `warn(msg)`, `err(msg)`.
