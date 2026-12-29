//! Guards for the patched crates in `vendor/` (see `vendor/README.md`).

use std::path::Path;

fn read(path: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(path);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("cannot read {}: {err}", path.display()))
}

/// Reading `instance_index` through a `let` draws sprites at the position of other sprites on
/// DirectX 12 (gfx-rs/wgpu#4564, with wgpu 30).
#[test]
fn sprite_shader_reads_the_instance_index_directly() {
    let shader = read("vendor/bevy_sprite_render/src/sprite_mesh/sprite_material.wesl");
    assert!(shader.contains("get_world_from_local(vertex.instance_index)"));
    assert!(
        !shader
            .lines()
            .any(|line| line.trim_start().starts_with("let instance_index"))
    );
}

/// Cargo ignores a patch whose version no longer matches. A patched crate has no `source` in the
/// lock file; when this fails after updating Bevy, check whether the copy is still needed.
#[test]
fn the_vendored_sprite_crate_is_the_one_in_use() {
    let lock = read("Cargo.lock").replace("\r\n", "\n");
    let entries: Vec<&str> = lock
        .split("[[package]]")
        .filter(|entry| entry.contains("\nname = \"bevy_sprite_render\"\n"))
        .collect();
    assert_eq!(entries.len(), 1, "one bevy_sprite_render in Cargo.lock");
    assert!(!entries[0].contains("\nsource = "), "the patch is not used");
}
