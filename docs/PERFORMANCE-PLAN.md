# Performance and memory plan

Status: **Phases 0, 1, 2, 3 (desktop BC3 + `nvidiactl` resolution), and 4 implemented and verified
(2026-12-12)**. Baseline and post-implementation measurements below are both from release builds
on the same machine.

## 1. Baseline vs. post-implementation (measured)

Machine: Linux (Fedora, Wayland), GTX 1050 Ti, NVIDIA 580 driver, user preferences (`framerate:
145`, `unlockedFramerate: false`, `vsyncMode: "Off"`, `TextureQuality: High` unless noted).
`VmRSS` is resident memory; `Heap (anon)` is `RssAnon` (private anonymous memory, matching the
in-game overlay's `PRIV` counter).

### Release build summary (`target/release/heaven`: 168 MB → 71 MB)

| Scene | VmRSS (before → after) | Heap / PRIV (before → after) | `/dev/nvidiactl` (before → after) | `lavapipe` + LLVM |
| :--- | ---: | ---: | ---: | ---: |
| Title screen, idle | 330 MB → **202.1 MiB** | 84 MB → **85.4 MiB** | 86 MB → **18.5 MiB** | 27 MB → **0.0 MiB** |
| `bopeebo` (mainStage) | 359 MB → **227.5 MiB** | 173 MB → **103.6 MiB** | 26 MB → **23.6 MiB** | 27 MB → **0.0 MiB** |
| `stress` (tankmanBattlefield) | 522 MB → **231.0 MiB** | 271 MB → **108.3 MiB** | 90 MB → **22.5 MiB** | 27 MB → **0.0 MiB** |
| `stress` (`TextureQuality::Compressed`, warm cache) | **225.9 MiB** | **104.9 MiB** | **20.5 MiB** | **0.0 MiB** |
| `stress` (`HEAVEN_WGPU_MEMORY_HINTS=memory`) | **230.3 MiB** | **107.3 MiB** | **21.9 MiB** | **0.0 MiB** |

### What the heap holds (release `[MemReport]`)

| Item | `bopeebo` (before → after) | `stress` (before → after) | Source |
| :--- | ---: | ---: | :--- |
| Decoded song PCM | ~40 MB → **1.01 MiB** (+2.3 MiB cmp) | ~66 MB → **1.10 MiB** (+3.5 MiB cmp) | `core/audio/stream.rs` (2 s lockstep rings) |
| CPU copies of textures | 38.7 MB (47 imgs) → **5.0 MiB** (7 imgs) | 102.7 MB (48 imgs) → **5.0 MiB** (7 imgs) | Remaining 5 MiB are Bevy's generated 512² font atlases |
| Compressed audio in `Assets<AudioSource>` | 0.1 MiB | 0.1 MiB | Released after stream worker starts |

### CPU and frame pacing (release, 10 s steady window at 145 FPS cap)

| Song | Process CPU (before → after) | FPS (before → after) | `heaven-hmr-watch` | `heaven-song-stream` |
| :--- | ---: | ---: | ---: | ---: |
| `bopeebo` | 227–261 % → **63.8 %** | 644 → **145.0** (6.89 ms) | 2.8 % → **absent** | **0.9 %** |
| `stress` | 166 % → **66.0 %** | uncapped → **145.0** (6.90 ms) | present → **absent** | **0.7 %** |

### Load times (release `[MemReport]`)

| Song | Total load time | Breakdown |
| :--- | ---: | :--- |
| `bopeebo` (RGBA8) | **0.672 s** | WaitLoadingUi 0.081 s, HudAndNoteskin 0.033 s, Stage 0.085 s, Characters 0.072 s, Audio 0.011 s, Scripts 0.003 s, WaitAll 0.036 s, HoldComplete 0.352 s |
| `stress` (RGBA8) | **1.036 s** | WaitLoadingUi 0.081 s, HudAndNoteskin 0.033 s, Stage 0.369 s, Characters 0.125 s, Audio 0.011 s, Scripts 0.043 s, WaitAll 0.021 s, HoldComplete 0.351 s |
| `stress` (BC3 warm cache) | **0.841 s** | Stage 0.283 s, Characters 0.073 s, Audio 0.005 s, WaitAll 0.013 s, HoldComplete 0.325 s |

### Transitions and leaks (release, `scripts/mem-cycle.py --trim`)

- **20-cycle song → song (`stress ↔ bopeebo`, 40 loads):**
  - After initial allocator/driver warm-up (cycles 1–5), memory plateaus flat: from cycle 6 to
    cycle 20, `bopeebo` RSS moves `236.1 → 236.2 MiB` (+0.1 MiB over 15 cycles), `stress` RSS
    moves `237.6 → 238.2 MiB`, and `nvidiactl` stays permanently flat at **24.2 MiB**.
  - Entities (`884`), images (`63`), layouts (`16`), `songMix` (`1.01 MiB`) and `sfx` (`0.63 MiB`)
    return to identical counts on every single cycle (**0 leaks**).
  - The ~1 MB/cycle "creep" observed in the earlier 4-cycle baseline was glibc arena warm-up, not
    an unbounded leak.
- **10-cycle full `Title → MainMenu → Freeplay → Song` (`bopeebo`, `stress`, 60 transitions):**
  - Plateaus after cycle 3 (`nvidiactl` stays flat at **24.2 MiB**). Cycles 6 → 10: `title`
    `236.3 → 236.7 MiB` (entities `610`, images `34`, `songMix` `0`), `menu` `236.7 → 237.1 MiB`
    (entities `615`, images `39`), `bopeebo` `240.6 → 240.6 MiB` (entities `884`, images `66`),
    `stress` `242.6 → 243.2 MiB`. **0 entity/asset leaks.**

### About comparing with other engines

Windows Task Manager's default "Memory" column is the *private* working set, which excludes the
mapped executable and shared driver libraries. The in-game `DebugDisplayMode::Advanced` overlay
shows both `RAM` (resident: Linux `VmRSS`, Windows working set) and `PRIV` (private memory in RAM:
Linux `RssAnon`, Windows private working set). These are the closest equivalents, not identical
counters: GPU drivers map their memory differently on each system.

Do not compare them with the Windows commit charge (`PrivateUsage`, "Private Bytes", Task Manager's
"Commit size"), which also counts memory that is not in RAM. `PRIV` showed it on Windows until
2026-12-28. Title screen, idle, `ci-release` build at `99639b7`, Windows 11, RTX 4050 Laptop, median
of 3 runs:

| Options | Working set (`RAM`) | Private working set (`PRIV`) | Commit charge |
| :--- | ---: | ---: | ---: |
| Default (Vulkan) | 443 MiB | 298 MiB | 997 MiB |
| Vulkan, `HEAVEN_WGPU_MEMORY_HINTS=memory` | 443 MiB | 298 MiB | 685 MiB |
| `--dx12` | 504 MiB | 382 MiB | 921 MiB |
| `--dx12`, `HEAVEN_WGPU_MEMORY_HINTS=memory` | 326 MiB | 204 MiB | 545 MiB |

That build drew sprites at the wrong positions with `--dx12`: naga 30.0.2 adds the first instance twice
when a shader copies `instance_index` into a `let` (gfx-rs/wgpu#4564, fixed in wgpu 31.0.0), and Bevy
0.20.1's sprite shader does that (bevyengine/bevy#26509). `vendor/bevy_sprite_render` carries Bevy's
fix.

With that fix, in songs on the same PC (RTX 4050, `ci-release`, botplay, 120 FPS cap, median of 4 runs;
CPU is % of one core, VRAM is the increase in the memory the GPU reports as used):

| | Song | CPU | Private working set | Commit charge | VRAM |
| :--- | :--- | ---: | ---: | ---: | ---: |
| Vulkan | `bopeebo` | 143 % | 326 MiB | 975 MiB | 564 MiB |
| Vulkan, `HEAVEN_WGPU_MEMORY_HINTS=memory` | `bopeebo` | 145 % | 333 MiB | 750 MiB | 332 MiB |
| `--dx12` | `bopeebo` | 163 % | 265 MiB | 808 MiB | 467 MiB |
| `--dx12`, `HEAVEN_WGPU_MEMORY_HINTS=memory` | `bopeebo` | 162 % | 249 MiB | 595 MiB | 267 MiB |
| Vulkan | `stress` | 150 % | 334 MiB | 1302 MiB | 884 MiB |
| Vulkan, `HEAVEN_WGPU_MEMORY_HINTS=memory` | `stress` | 149 % | 335 MiB | 1001 MiB | 588 MiB |
| `--dx12` | `stress` | 171 % | 427 MiB | 1225 MiB | 723 MiB |
| `--dx12`, `HEAVEN_WGPU_MEMORY_HINTS=memory` | `stress` | 172 % | 283 MiB | 885 MiB | 523 MiB |

All four hold 120 FPS. Without a cap, `stress` runs at 298 FPS on Vulkan (301 with the memory hint) and
258 on DirectX 12 (257).

`memory` is the default on Windows since then. Before that change it was compared with `performance`
on Vulkan, on both GPUs of that PC:

- Eight song changes through Freeplay (3 runs per mode and GPU, one `performance` run on the Radeon
  discarded): loading takes 1.28 s with both, and the longest frame while loading is 107 against
  104 ms on the RTX 4050 and 103 against 104 ms on the Radeon 760M. Memory does not grow more.
- Radeon 760M at 120 FPS (7 runs per mode): same frame times and CPU use. It has no memory of its own,
  so the saving is RAM: private working set 747 -> 518 MiB in `bopeebo` and 1075 -> 774 MiB in
  `stress` (last 4 runs). One `memory` run of `stress` fell to 115 FPS while files were being edited on
  the PC; it did not happen again in the 8 runs repeated on an idle PC.

## 2. Phases and completion status

### Phase 0: measurement harness — **Done**

1. **Memory breakdown in overlay & log**: `crates/heaven-app/src/process_memory.rs` +
   `fps_counter.rs` (`RAM` + `PRIV`); `src/utils/mem_report.rs` (`MemReportPlugin`,
   `HEAVEN_MEM_REPORT=1`, `HEAVEN_MEM_REPORT_INTERVAL`) reporting resident/private/file/shmem/dev,
   entities, images + CPU-copy bytes, audio sources, streaming song ring PCM + compressed bytes,
   SFX PCM bytes, layouts, and FPS.
2. **Scripts in `scripts/`**: `scripts/mem-sample.sh` (250 ms `/proc` + `smaps` sampler) and
   `scripts/mem-cycle.py` (song→song and `--via-menu` / `--include-title` cycler).
3. **Menu cycle automation**: Editor Bridge protocol `1.1.0` (`exit_to_menu`, `open_menu` incl.
   `title`, `menu_launch`, `mem_report`, `trim_heap`).
4. **Per-step load timing logs**: `[LoadPipeline]` debug logs in `src/play/plugin/load_pipeline.rs`
   plus `[MemReport] load` summary on completion.
5. **Leak unit tests**: `tests/unit/mem_report.rs`, `tests/unit/editor_bridge.rs`, and extended
   `tests/unit/play_plugin.rs` (`menu_navigation_does_not_leak_entities_or_assets` +
   `play_menu_play_cycles_do_not_leak_entities_or_assets`).

### Phase 1: quick wins — **Done**

| # | Task | Status & measured result |
| :--- | :--- | :--- |
| 1.1 | **Framerate cap** (`src/core/frame_limiter.rs`) | Done. Fixed-cadence sleep + spin in `Last`, live via `UserPreferences::revision()`, works alongside VSync. CPU 227–261 % → 63.8 % (`bopeebo`), 644 → 145.0 FPS. |
| 1.2 | **GPU-only textures** (`src/core/render/texture_quality.rs`) | Done. All gameplay, UI and shader aux textures load with `RENDER_WORLD` and load-time nearest samplers; note splashes run `convert_screen_image_to_alpha` before upload. CPU copies 38.7 / 102.7 MB → 5.0 MiB (Bevy font atlases only). Pixel art (`senpai`) and splashes verified visually. |
| 1.3 | **Move baked mask sheets** (`AnimateAtlas::take_baked_bevy_images`) | Done. All callers (characters, stages, script props, `AttachCharAtlas`) move pixels via `std::mem::take`; cloning helpers removed. |
| 1.4 | **Release profile** (`Cargo.toml`) | Done (`opt-level = 3`, `lto = "fat"`, `codegen-units = 1`, `strip = true`). Binary 168 MB → 71 MB (−58 %). |
| 1.5 | **Hot-reload watcher gated** (`--hot-reload` / `--no-hot-reload`) | Done. Off by default in release builds (`heaven-hmr-watch` 2.8 % → absent). |
| 1.6 | **Linux Vulkan driver filter** (`src/lib.rs`) | Done. Disabling `lvp_icd*` alone left 24.7 MB of `libLLVM` mapped via RADV; filtering `lvp_icd*,radeon_icd*` (keeping `radeon_icd*` on AMD GPUs and respecting any user `VK_*` env var) brought LLVM mappings from 27.8 MB → 0.0 MiB. |

### Phase 2: stream song audio — **Done**

Implemented in `src/core/audio/{decode,stream,mixer,player}.rs` with 17 unit tests in
`tests/unit/audio_streaming.rs` (including an ignored exhaustive seek check across all 204
versioned stems):

- Compressed stems stay in memory (2.3 MiB in `bopeebo`, 3.5 MiB in `stress`).
- One `"heaven-song-stream"` worker per song decodes all stems in lockstep into 2-second ring
  buffers (~0.38 MiB per 48 kHz stereo stem; 1.01–1.10 MiB total in `bopeebo`/`stress`).
- Stateful streaming resampling handles mixed sample rates (44.1 / 48 kHz); `OggIndex` performs
  sample-exact Ogg Vorbis page-cut seeks with decode-from-start fallback.
- `cursor_frames` clock is unchanged; short SFX remain on `PcmSfxCache`.

### Phase 3: GPU memory and large textures — **Done**

1. **`/dev/nvidiactl` & high-water mark resolved**: After Phase 1/2, `nvidiactl` dropped from
   86 MB (Title) / 90 MB (`stress`) to **18.5–22.5 MiB**, and plateaus at **24.2 MiB** across
   20 song cycles and 10 full menu cycles (no +68 MB high-water retention). `HEAVEN_WGPU_MEMORY_HINTS=memory`
   shaves another ~0.6 MiB (`22.5 → 21.9 MiB`), confirming the remaining ~18–24 MiB is fixed
   driver/wgpu baseline overhead.
2. **Optional desktop GPU texture compression (`Options → Performance → Texture Quality`)**:
   - `High` (default): GPU-only RGBA8. Filtered (non-pixel-art) textures are decoded by the
     engine and get an alpha bleed pass before upload; pixel art uses Bevy's loader directly.
   - `Compressed`: encodes non-pixel-art textures to BC3 (DXT5) sRGB using pure-Rust `texpresso`
     2.0.2 (MIT), cached atomically under `userdata/texture-cache/`, awaited by `PlayPreloadTracker`.
     ~4× less VRAM; `stress` warm-cache load time drops from 1.036 s to 0.841 s with no visual
     degradation.
   - `Low`: `Compressed` at half the width and height (textures of at least 256x256 pixels), RGBA8
     when the GPU has no BC support. The image keeps declaring its full size, so atlas layouts and
     sizes read on the CPU do not change.
   - Pixel-art textures (`nearest`) are never compressed.

### Phase 4: loading, parsing and transitions — **Done**

1. Load timings measured via `[LoadPipeline]` / `[MemReport] load`: `bopeebo` 0.672 s, `stress`
   1.036 s (0.841 s warm BC3); `HoldComplete` UI hold accounts for ~0.35 s of that.
2. Selective single-difficulty `notes.json` parsing (`src/play/song/mod.rs`): ~2× faster (0.95 →
   0.50 ms on `stress`), ~8× less peak heap (589 → 73 KiB), byte-for-byte identical across all
   versioned charts.
3. 20-cycle song→song check: confirmed flat plateau after cycle 5 (no leak).
4. 10-cycle `Title → MainMenu → Freeplay → Song` check: confirmed 0 entity/asset leaks.
5. `request_heap_trim` verified on Title exit, MainMenu exit, Play enter/exit, and in-play song
   reload (`src/play/plugin/tick.rs`).

### Phase 5: optional, future work

- Alternative allocator (`mimalloc`): not needed for current targets; measure before adopting.
- Splitting the `heaven` monolith into crates: build-time and ownership improvement, not RAM.
- Cache size cap / LRU eviction for `userdata/texture-cache/`.

## 3. Targets — **All met**

| Target (release build) | Goal | Measured |
| :--- | :--- | :--- |
| Week 1 (`bopeebo`) private heap | ≤ 120 MB | **103.6 MiB** |
| Heaviest week (`stress`) private heap | ≤ 180 MB | **108.3 MiB** (**104.9 MiB** BC3) |
| 10 menu → song → menu cycles | No growth / leaks | **0 entity/asset leaks**, flat after warm-up |
| CPU at configured framerate cap (145 FPS) | ≤ 100 % (1 core) | **63.8 %** (`bopeebo`), **66.0 %** (`stress`) |

## 4. Frame time (2026-12-30)

Same `ci-release` profile before (`7a488ab` plus the frame report) and after, measured with
`scripts/bench.py` on a Ryzen 7 5700X, GTX 1050 Ti, Linux, Vulkan, 1280x720, botplay. Median of 3
runs in alternating order; frame times come from the game itself. CPU is % of one core.

Without a frame-rate cap (song time 5-65 s for `tremendous` and `stress`, 5-20 s for the others):

| Song | FPS | 1% low | p99 ms | CPU % | Entities |
| :--- | ---: | ---: | ---: | ---: | ---: |
| `everybodyisworthless` (SV) | 202 -> 940 | 168 -> 318 | 5.69 -> 2.30 | 167 -> 176 | 3173 -> 988 |
| `tremendous` (SV) | 306 -> 689 | 241 -> 276 | 3.93 -> 2.89 | 230 -> 142 | 14217 -> 1214 |
| `nacreous-snowmelt` (SV) | 428 -> 712 | 300 -> 280 | 3.07 -> 2.74 | 249 -> 141 | 7341 -> 1115 |
| `bopeebo` | 632 -> 1014 | 275 -> 331 | 3.06 -> 2.19 | 270 -> 177 | same |
| `phantom-train-journey` | 627 -> 1003 | 163 -> 322 | 5.72 -> 2.79 | 290 -> 199 | same |
| `blazin` | 549 -> 727 | 250 -> 284 | 3.50 -> 3.12 | 256 -> 146 | same |
| `stress` | 434 -> 604 | 226 -> 267 | 3.71 -> 3.05 | 200 -> 120 | same |
| `obliterated` | 321 -> 346 | 182 -> 202 | 4.90 -> 4.33 | 165 -> 88 | same |
| `spaghetti-lua` (10 cameras) | 252 -> 291 | 151 -> 172 | 5.91 -> 5.21 | 179 -> 119 | same |

All of them now wait for the GPU (92-99 % busy). In `nacreous-snowmelt` it had time to spare before,
which is why its uncapped 1% low is a little lower; the capped runs below do not show it.

With a cap (one run each, 5-20 s): the average is the cap in every case, what changes is how even the
frames are.

| Song, cap | 1% low | p99 ms | CPU % |
| :--- | ---: | ---: | ---: |
| `tremendous`, 60 | 54.6 -> 60.0 | 18.04 -> 16.67 | 53 -> 21 |
| `tremendous`, 144 | 127.5 -> 143.4 | 7.63 -> 6.95 | 118 -> 42 |
| `tremendous`, 240 | 199.2 -> 237.8 | 4.82 -> 4.18 | 191 -> 67 |
| `stress`, 60 | 55.9 -> 60.0 | 17.66 -> 16.67 | 35 -> 19 |
| `stress`, 144 | 132.5 -> 144.0 | 7.35 -> 6.95 | 77 -> 39 |
| `stress`, 240 | 213.0 -> 238.8 | 4.52 -> 4.17 | 125 -> 62 |

At 1920x1080 without a cap (3-11 s): `stress` 193 -> 277 FPS (4 runs), `tremendous` 244 -> 336 and
`bopeebo` 269 -> 438 (one run each).

Loading at 60 FPS: `stress` 1.53 -> 0.93 s, `tremendous` 1.32 -> 1.04 s (SSD, files cached by the
system; no hard disk was available to measure one).

Cost: about 25 MiB more shared memory of the graphics driver, which came with running the systems in
series (private memory is the same), and about 15 MiB more at the peak of a load with three props at
once. Video memory does not change.

What each change gave, measured one after another:

| Change | Effect |
| :--- | :--- |
| Notes in play by time and view (`early_notes`) with a single copy to the window and resting cameras | `tremendous` 293 -> 671 FPS, `bopeebo` 572 -> 755 |
| Meshes without the empty cells (`sprite_trim`) | `stress` 504 -> 572 FPS, transparent pass 1.34 -> 1.13 ms |
| Systems in series (`serial_schedules`) | `bopeebo` 769 -> 1020 FPS, CPU of `stress` 252 -> 117 % |
| Three stage props at once | Stage step of `stress` at 60 FPS 0.73 -> 0.18 s |

Measured and left out:

- A cache of resolved mod paths: a load makes about 2400 `stat` calls, 5 ms in all.
- Rewriting the JSON Patch code: it already undoes failed patches without copying the document and
  parses the file once for all mods.
- Splitting or merging systems by hand: no engine function takes more than about 1 % of the CPU.
- Compressing the trimmed meshes as Bevy does its quad: Bevy 0.20.1 then draws them in the wrong
  place.

Still open. With the GPU as the limit, what is left is mostly the transparent pass: 2.5 ms in
`obliterated`, which draws the area of the screen 10 times per frame, 1.7 ms in `spaghetti-lua` (12.6
times) and 1.2 ms in `stress` (6.3 times). Drawing the opaque parts of large pictures front to back
could save part of it (not tried). `spaghetti-lua` also spends 0.53 ms on copies to the window, against
0.07 ms in the others.
