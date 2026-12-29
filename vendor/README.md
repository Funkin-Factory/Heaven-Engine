# Vendored crates

Copies of crates.io packages with a local fix, used through `[patch.crates-io]` in the root
`Cargo.toml`. They are outside the Cargo workspace, keep their own licences and are not
reformatted, so that they can be compared with the published package.

| Crate | Version | Licence | Change | Remove when |
| :--- | :--- | :--- | :--- | :--- |
| `bevy_sprite_render` | 0.20.1 | MIT OR Apache-2.0 | `src/sprite_mesh/sprite_material.wesl` reads `vertex.instance_index` at each use instead of through a `let`, as in [bevyengine/bevy#26657](https://github.com/bevyengine/bevy/pull/26657). naga 30 adds the first instance twice to such a copy ([gfx-rs/wgpu#4564](https://github.com/gfx-rs/wgpu/issues/4564)), so DirectX 12 drew sprites at the position of other sprites. | Bevy is updated to a release that includes that change. |

Not copied: `Cargo.lock`, `Cargo.toml.orig` and Cargo's own metadata files.
