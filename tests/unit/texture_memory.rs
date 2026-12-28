//! Unit tests for the texture_memory work package (see docs/PERFORMANCE-PLAN.md).

use std::path::{Path, PathBuf};

use bevy::asset::{AssetPlugin, RenderAssetUsages};
use bevy::image::{CompressedImageFormats, ImagePlugin, ImageSampler, ImageType};
use bevy::math::URect;
use bevy::prelude::*;
use bevy::render::render_resource::TextureFormat;

use crate::animations::animate_atlas::{AnimateAtlas, BakedSheetImage};
use crate::core::preferences::TextureQuality;
use crate::core::render::texture_quality::{
    HALF_MIN_PIXELS, PreparedFrom, TEXTURE_ENCODER_VERSION, TextureEncoding, TextureLoad,
    bleed_transparent_rgb, cache_key, downscale_rgba, encode_bc3, encoding_for,
    ensure_nearest_sampler, is_nearest_sampler, is_reduced, load_texture, pad_to_multiple,
    prepare_texture, read_cache, soften_halo_edges, write_cache,
};

fn assets_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("assets")
}

fn asset_bytes(rel: &str) -> Vec<u8> {
    std::fs::read(assets_dir().join(rel)).unwrap_or_else(|e| panic!("read {rel}: {e}"))
}

/// 9x12 RGBA pixel-art digit (width not a multiple of 4).
const ODD_PNG: &str = "gameplay/noteskins/pixel/popup/digit-1.png";
/// 32x32 image (multiple of 4).
const EVEN_PNG: &str = "ui/cursor/desktop/cursor-crosshair.png";

fn decode_rgba(rel: &str) -> Image {
    let img = Image::from_buffer(
        &asset_bytes(rel),
        ImageType::Extension("png"),
        CompressedImageFormats::NONE,
        true,
        ImageSampler::Default,
        RenderAssetUsages::MAIN_WORLD,
    )
    .expect("decode png");
    if img.texture_descriptor.format == TextureFormat::Rgba8UnormSrgb {
        img
    } else {
        img.convert(TextureFormat::Rgba8UnormSrgb)
            .expect("convert to rgba8")
    }
}

fn temp_cache_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "heaven-texture-cache-test-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn bc3_decode(data: &[u8], w: u32, h: u32) -> Vec<u8> {
    let mut out = vec![0u8; (w * h * 4) as usize];
    texpresso::Format::Bc3.decompress(data, w as usize, h as usize, &mut out);
    out
}

fn texture_test_app() -> App {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin {
            file_path: assets_dir().to_string_lossy().into_owned(),
            ..default()
        },
        ImagePlugin::default(),
    ));
    app.register_asset_loader(bevy::image::ImageLoader::new(CompressedImageFormats::NONE));
    app
}

/// The processed-texture share map is process-wide, but asset ids belong to one `AssetServer`.
/// Two apps (parallel unit tests) loading the same path must each get their own texture: a
/// handle from the other app never shows up in this app's `Assets<Image>`.
#[test]
fn processed_texture_is_not_shared_across_apps() {
    let screen_opts = TextureLoad {
        screen_to_alpha: true,
        ..TextureLoad::atlas(false)
    };
    let mut first = texture_test_app();
    let mut second = texture_test_app();
    let first_server = first.world().resource::<AssetServer>().clone();
    let second_server = second.world().resource::<AssetServer>().clone();
    let first_handle = load_texture(&first_server, ODD_PNG, screen_opts);
    let second_handle = load_texture(&second_server, ODD_PNG, screen_opts);

    let loaded = |app: &App, handle: &Handle<Image>| {
        app.world().resource::<Assets<Image>>().contains(handle)
    };
    for _ in 0..2000 {
        first.update();
        second.update();
        if loaded(&first, &first_handle) && loaded(&second, &second_handle) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(loaded(&first, &first_handle), "first app texture loads");
    assert!(
        loaded(&second, &second_handle),
        "second app must not receive the first app's handle"
    );
}

#[test]
fn helper_loads_gpu_only_with_load_time_sampler() {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin {
            file_path: assets_dir().to_string_lossy().into_owned(),
            ..default()
        },
        ImagePlugin::default(),
    ));
    // Without the render plugin nobody registers the PNG loader: do what it does.
    app.register_asset_loader(bevy::image::ImageLoader::new(CompressedImageFormats::NONE));
    let server = app.world().resource::<AssetServer>().clone();
    let plain = load_texture(&server, EVEN_PNG, TextureLoad::plain(false));
    let pixel = load_texture(&server, ODD_PNG, TextureLoad::plain(true));
    let legacy = crate::play::characters::asset_cache::load_gpu_only_texture(
        &server,
        "ui/cursor/desktop/cursor-cell.png".to_string(),
        false,
    );
    // Processed path (`add_async`, read through the asset source): shared like path loads.
    let screen_opts = TextureLoad {
        screen_to_alpha: true,
        ..TextureLoad::atlas(false)
    };
    let processed = load_texture(&server, ODD_PNG, screen_opts);
    let processed_again = load_texture(&server, ODD_PNG, screen_opts);
    assert_eq!(processed.id(), processed_again.id());
    for _ in 0..2000 {
        app.update();
        let images = app.world().resource::<Assets<Image>>();
        if [&plain, &pixel, &legacy, &processed]
            .iter()
            .all(|h| images.contains(*h))
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let images = app.world().resource::<Assets<Image>>();
    for handle in [&plain, &pixel, &legacy, &processed] {
        let img = images.get(handle).expect("texture should load");
        assert_eq!(
            img.asset_usage,
            RenderAssetUsages::RENDER_WORLD,
            "textures must be GPU-only so Bevy drops the CPU copy after the upload"
        );
    }
    let pixel_img = images.get(&pixel).expect("pixel texture");
    assert!(
        is_nearest_sampler(&pixel_img.sampler),
        "pixel art gets the nearest sampler at load time"
    );
    let plain_img = images.get(&plain).expect("plain texture");
    assert!(matches!(plain_img.sampler, ImageSampler::Default));
}

#[test]
fn nearest_fallback_never_touches_uploaded_or_already_nearest_images() {
    let mut images = Assets::<Image>::default();
    let mut uploaded = decode_rgba(EVEN_PNG);
    uploaded.data = None; // what Bevy leaves after extracting a GPU-only image
    let uploaded = images.add(uploaded);
    let mut nearest = decode_rgba(EVEN_PNG);
    nearest.sampler = ImageSampler::nearest();
    let nearest = images.add(nearest);
    let pending = images.add(decode_rgba(EVEN_PNG));
    assert!(ensure_nearest_sampler(&mut images, &uploaded));
    assert!(ensure_nearest_sampler(&mut images, &nearest));
    assert!(ensure_nearest_sampler(&mut images, &pending));
    assert!(matches!(
        images.get(&uploaded).map(|i| &i.sampler),
        Some(ImageSampler::Default)
    ));
    assert!(
        images
            .get(&pending)
            .is_some_and(|i| is_nearest_sampler(&i.sampler))
    );
    assert!(!ensure_nearest_sampler(&mut images, &Handle::default()));
}

#[test]
fn padding_keeps_texel_positions_and_atlas_uvs() {
    let (w, h) = (5u32, 3u32);
    let src: Vec<u8> = (0..w * h * 4).map(|i| (i % 251) as u8 + 1).collect();
    let (padded, pw, ph) = pad_to_multiple(src.clone(), w, h, 4).expect("pad");
    assert_eq!((pw, ph), (8, 4));
    for y in 0..ph {
        for x in 0..pw {
            let at = ((y * pw + x) * 4) as usize;
            let texel = &padded[at..at + 4];
            if x < w && y < h {
                let s = ((y * w + x) * 4) as usize;
                assert_eq!(texel, &src[s..s + 4], "texel ({x},{y}) must not move");
            } else {
                assert_eq!(texel, &[0, 0, 0, 0], "padding must be transparent");
            }
        }
    }
    // Bevy maps atlas/rect sprites with `rect / gpu_image_size`: the texel range a frame
    // samples is the same before and after padding, and the sprite size is the rect size.
    let rect = URect::new(1, 0, 4, 3);
    let uv_min = rect.min.as_vec2() / Vec2::new(pw as f32, ph as f32);
    let uv_max = rect.max.as_vec2() / Vec2::new(pw as f32, ph as f32);
    assert_eq!(uv_min * Vec2::new(pw as f32, ph as f32), rect.min.as_vec2());
    assert_eq!(uv_max * Vec2::new(pw as f32, ph as f32), rect.max.as_vec2());
    // Already aligned images are returned without copying.
    let aligned = vec![7u8; 8 * 4 * 4];
    let ptr = aligned.as_ptr();
    let (same, aw, ah) = pad_to_multiple(aligned, 8, 4, 4).expect("pad aligned");
    assert_eq!((aw, ah), (8, 4));
    assert_eq!(same.as_ptr(), ptr);
    assert!(pad_to_multiple(vec![0; 3], 5, 3, 4).is_none());
    assert!(pad_to_multiple(vec![], 0, 3, 4).is_none());
    assert!(pad_to_multiple(vec![], 5, 0, 4).is_none());
}

#[test]
fn bc3_encode_round_trip_size_and_format() {
    let (w, h) = (16u32, 8u32);
    let mut rgba = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let opaque = x < 8;
            rgba.extend_from_slice(&[200, 40, 10, if opaque { 255 } else { 0 }]);
            let _ = y;
        }
    }
    let bc3 = encode_bc3(&rgba, w, h).expect("encode");
    assert_eq!(bc3.len(), (w as usize / 4) * (h as usize / 4) * 16);
    let back = bc3_decode(&bc3, w, h);
    for (a, b) in rgba.chunks(4).zip(back.chunks(4)) {
        assert_eq!(a[3], b[3], "flat alpha blocks are exact");
        if a[3] == 255 {
            for c in 0..3 {
                assert!(a[c].abs_diff(b[c]) <= 8, "colour {a:?} vs {b:?}");
            }
        }
    }
    assert!(
        encode_bc3(&rgba, 15, 8).is_none(),
        "non-multiple of 4 is rejected"
    );
    assert!(
        encode_bc3(&rgba[4..], w, h).is_none(),
        "size mismatch is rejected"
    );

    // Large enough to use the threaded strip path; must equal the single-threaded result.
    let (bw, bh) = (256u32, 132u32);
    let big: Vec<u8> = (0..bw * bh * 4)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect();
    let threaded = encode_bc3(&big, bw, bh).expect("encode big");
    let mut single = vec![0u8; texpresso::Format::Bc3.compressed_size(bw as usize, bh as usize)];
    texpresso::Format::Bc3.compress(
        &big,
        bw as usize,
        bh as usize,
        texpresso::Params {
            algorithm: texpresso::Algorithm::RangeFit,
            weigh_colour_by_alpha: true,
            ..texpresso::Params::default()
        },
        &mut single,
    );
    assert_eq!(threaded, single);
}

#[test]
fn prepare_texture_encodes_atlas_sheets_and_keeps_mapping() {
    let bytes = asset_bytes(ODD_PNG);
    let source = decode_rgba(ODD_PNG);
    let (w, h) = (source.width(), source.height());
    assert!(!w.is_multiple_of(4), "fixture should need padding");
    let prepared = prepare_texture(
        ODD_PNG,
        &bytes,
        TextureLoad::atlas(false),
        TextureEncoding::Bc3,
        None,
    )
    .expect("prepare");
    assert_eq!(prepared.from, PreparedFrom::Encoded);
    let img = prepared.image;
    assert_eq!(
        img.texture_descriptor.format,
        TextureFormat::Bc3RgbaUnormSrgb
    );
    assert_eq!(img.asset_usage, RenderAssetUsages::RENDER_WORLD);
    let (pw, ph) = (img.width(), img.height());
    assert_eq!((pw, ph), (w.div_ceil(4) * 4, h.div_ceil(4) * 4));
    let data = img.data.as_ref().expect("bc3 data");
    let back = bc3_decode(data, pw, ph);
    let src = source.data.as_ref().expect("rgba");
    for y in 0..ph {
        for x in 0..pw {
            let b = &back[((y * pw + x) * 4) as usize..][..4];
            if x < w && y < h {
                let s = &src[((y * w + x) * 4) as usize..][..4];
                assert!(
                    s[3].abs_diff(b[3]) <= 24,
                    "alpha at ({x},{y}): {s:?} vs {b:?}"
                );
            } else {
                assert!(
                    b[3] <= 8,
                    "padding at ({x},{y}) must stay transparent: {b:?}"
                );
            }
        }
    }

    // A plain sprite (whole image drawn, size read on the CPU) is never padded.
    let plain = prepare_texture(
        ODD_PNG,
        &bytes,
        TextureLoad::PLAIN,
        TextureEncoding::Bc3,
        None,
    )
    .expect("prepare plain");
    assert_eq!(plain.from, PreparedFrom::Uncompressed);
    assert_eq!((plain.image.width(), plain.image.height()), (w, h));
    assert_eq!(plain.image.asset_usage, RenderAssetUsages::RENDER_WORLD);
}

#[test]
fn screen_to_alpha_conversion_happens_before_upload() {
    let bytes = asset_bytes(EVEN_PNG);
    let mut expected = decode_rgba(EVEN_PNG);
    crate::play::notes::effects::blend_alpha::convert_screen_image_to_alpha(&mut expected);
    // Filtered textures also get the alpha bleed pass after the conversion.
    let (ew, eh) = (expected.width(), expected.height());
    assert!(bleed_transparent_rgb(
        expected.data.as_mut().expect("rgba"),
        ew,
        eh
    ));
    let prepared = prepare_texture(
        EVEN_PNG,
        &bytes,
        TextureLoad {
            screen_to_alpha: true,
            ..TextureLoad::atlas(false)
        },
        TextureEncoding::Rgba8,
        None,
    )
    .expect("prepare");
    assert_eq!(prepared.image.asset_usage, RenderAssetUsages::RENDER_WORLD);
    assert_eq!(
        prepared.image.data, expected.data,
        "same pixels as the old in-place path plus the alpha bleed"
    );

    // Screen-to-alpha conversion also composes cleanly with BC3 compression and gets a distinct
    // cache key from unconverted sheets.
    let screen_bc3 = prepare_texture(
        EVEN_PNG,
        &bytes,
        TextureLoad {
            screen_to_alpha: true,
            ..TextureLoad::atlas(false)
        },
        TextureEncoding::Bc3,
        None,
    )
    .expect("prepare screen bc3");
    assert_eq!(screen_bc3.from, PreparedFrom::Encoded);
    assert_eq!(
        screen_bc3.image.texture_descriptor.format,
        TextureFormat::Bc3RgbaUnormSrgb
    );
    assert_eq!(
        screen_bc3.image.asset_usage,
        RenderAssetUsages::RENDER_WORLD
    );
    assert_ne!(
        cache_key(
            EVEN_PNG,
            &bytes,
            TextureLoad {
                screen_to_alpha: true,
                ..TextureLoad::atlas(false)
            },
            TextureEncoding::Bc3
        )
        .file_name,
        cache_key(
            EVEN_PNG,
            &bytes,
            TextureLoad::atlas(false),
            TextureEncoding::Bc3
        )
        .file_name,
    );
}

#[test]
fn cache_key_changes_with_source_options_and_version() {
    let bytes = asset_bytes(EVEN_PNG);
    let base = cache_key(EVEN_PNG, &bytes, TextureLoad::PLAIN, TextureEncoding::Bc3);
    assert_eq!(
        base,
        cache_key(EVEN_PNG, &bytes, TextureLoad::PLAIN, TextureEncoding::Bc3)
    );
    let mut edited = bytes.clone();
    if let Some(last) = edited.last_mut() {
        *last ^= 1;
    }
    let changed = cache_key(EVEN_PNG, &edited, TextureLoad::PLAIN, TextureEncoding::Bc3);
    assert_ne!(
        base.file_name, changed.file_name,
        "content change must miss"
    );
    let mut longer = bytes.clone();
    longer.push(0);
    assert_ne!(
        base.file_name,
        cache_key(EVEN_PNG, &longer, TextureLoad::PLAIN, TextureEncoding::Bc3).file_name
    );
    assert_ne!(
        base.file_name,
        cache_key(
            "other.png",
            &bytes,
            TextureLoad::PLAIN,
            TextureEncoding::Bc3
        )
        .file_name
    );
    assert_ne!(
        base.file_name,
        cache_key(
            EVEN_PNG,
            &bytes,
            TextureLoad::atlas(false),
            TextureEncoding::Bc3
        )
        .file_name
    );
    assert!(
        base.ident
            .starts_with(&format!("v{TEXTURE_ENCODER_VERSION}|bc3|"))
    );
}

#[test]
fn disk_cache_round_trip_and_reuse() {
    let dir = temp_cache_dir("roundtrip");
    let bytes = asset_bytes(EVEN_PNG);
    let opts = TextureLoad::atlas(false);
    let first =
        prepare_texture(EVEN_PNG, &bytes, opts, TextureEncoding::Bc3, Some(&dir)).expect("first");
    assert_eq!(first.from, PreparedFrom::Encoded);
    let second =
        prepare_texture(EVEN_PNG, &bytes, opts, TextureEncoding::Bc3, Some(&dir)).expect("second");
    assert_eq!(second.from, PreparedFrom::Cache);
    assert_eq!(first.image.data, second.image.data);
    assert_eq!(
        first.image.texture_descriptor.size,
        second.image.texture_descriptor.size
    );
    assert_eq!(
        second.image.texture_descriptor.format,
        TextureFormat::Bc3RgbaUnormSrgb
    );

    // A changed source misses the cache.
    let mut edited = bytes.clone();
    edited.push(0);
    let key = cache_key(EVEN_PNG, &edited, opts, TextureEncoding::Bc3);
    assert!(read_cache(&dir, &key, ImageSampler::Default).is_none());

    // A file whose stored identity differs (hash collision) or is truncated is rejected.
    let real = cache_key(EVEN_PNG, &bytes, opts, TextureEncoding::Bc3);
    let mut forged = real.clone();
    forged.ident.push('x');
    assert!(read_cache(&dir, &forged, ImageSampler::Default).is_none());
    write_cache(&dir, &real, 4, 4, &[0u8; 8]);
    assert!(read_cache(&dir, &real, ImageSampler::Default).is_none());
    // Overflowing dimensions in a corrupt cache header must return None, never panic.
    write_cache(&dir, &real, u32::MAX - 3, u32::MAX - 3, &[0u8; 16]);
    assert!(read_cache(&dir, &real, ImageSampler::Default).is_none());

    // Source assets are never written: only the cache directory changes.
    assert_eq!(asset_bytes(EVEN_PNG), bytes);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pixel_art_and_high_quality_are_never_compressed() {
    assert!(!TextureLoad::plain(true).compressible());
    assert!(!TextureLoad::atlas(true).compressible());
    assert!(
        !TextureLoad {
            keep_uncompressed: true,
            ..TextureLoad::PLAIN
        }
        .compressible()
    );
    assert!(TextureLoad::PLAIN.compressible());
    assert!(TextureLoad::atlas(false).compressible());

    assert_eq!(
        encoding_for(TextureQuality::High, Some(true)),
        TextureEncoding::Rgba8
    );
    assert_eq!(
        encoding_for(TextureQuality::Compressed, Some(true)),
        TextureEncoding::Bc3
    );
    assert_eq!(
        encoding_for(TextureQuality::Compressed, Some(false)),
        TextureEncoding::Rgba8,
        "no BC support falls back to High"
    );
    assert_eq!(
        encoding_for(TextureQuality::Compressed, None),
        TextureEncoding::Rgba8
    );
    assert_eq!(
        encoding_for(TextureQuality::Low, Some(true)),
        TextureEncoding::HalfBc3
    );
    assert_eq!(
        encoding_for(TextureQuality::Low, Some(false)),
        TextureEncoding::HalfRgba8
    );
    assert_eq!(
        encoding_for(TextureQuality::Low, None),
        TextureEncoding::HalfRgba8
    );
}

#[test]
fn baked_sheets_are_moved_not_duplicated() {
    let mut atlas = AnimateAtlas {
        spritemap_count: 1,
        baked_sheets: vec![
            BakedSheetImage {
                width: 4,
                height: 2,
                rgba: vec![9u8; 4 * 2 * 4],
            },
            BakedSheetImage {
                width: 2,
                height: 2,
                rgba: vec![5u8; 2 * 2 * 4],
            },
        ],
        ..Default::default()
    };
    let src_ptr = atlas.baked_sheets[0].rgba.as_ptr();
    let layouts_before = atlas.build_layouts().0.len();
    let images = atlas.take_baked_bevy_images();
    assert_eq!(images.len(), 2);
    let first = images[0].data.as_ref().expect("baked pixels");
    assert_eq!(first.as_ptr(), src_ptr, "pixels are moved, not cloned");
    assert_eq!(first.len(), 4 * 2 * 4);
    assert_eq!(images[0].asset_usage, RenderAssetUsages::RENDER_WORLD);
    for sheet in &atlas.baked_sheets {
        assert!(sheet.rgba.is_empty());
        assert_eq!(sheet.rgba.capacity(), 0, "no CPU copy stays in the atlas");
    }
    assert_eq!(atlas.baked_sheets[0].width, 4, "sizes stay for layouts");
    assert_eq!(atlas.build_layouts().0.len(), layouts_before);

    let mut other = AnimateAtlas {
        baked_sheets: vec![BakedSheetImage {
            width: 1,
            height: 1,
            rgba: vec![1, 2, 3, 4],
        }],
        ..Default::default()
    };
    other.drop_baked_pixels();
    assert_eq!(other.baked_sheets[0].rgba.capacity(), 0);
}

/// Straightforward single-threaded reference for `bleed_transparent_rgb`.
fn bleed_reference(rgba: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut out = rgba.to_vec();
    for y in 0..h {
        for x in 0..w {
            let at = (y * w + x) * 4;
            if rgba[at + 3] != 0 {
                continue;
            }
            let (mut sum, mut weight) = ([0u32; 3], 0u32);
            for ny in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for nx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    let n = (ny * w + nx) * 4;
                    let a = u32::from(rgba[n + 3]);
                    for c in 0..3 {
                        sum[c] += u32::from(rgba[n + c]) * a;
                    }
                    weight += a;
                }
            }
            for c in 0..3 {
                if let Some(v) = (sum[c] + weight / 2).checked_div(weight) {
                    out[at + c] = v as u8;
                }
            }
        }
    }
    out
}

/// Transparent texels next to a visible one take its colour, so bilinear filtering no longer
/// pulls the white stored in them into the edge (the light fringe seen on Story Mode images).
#[test]
fn alpha_bleed_colours_transparent_neighbours_only() {
    // 4x1: [red a255][white a0][white a0][white a0] and 3x... row with a far transparent texel.
    let mut row = vec![
        255, 65, 120, 255, //
        255, 255, 255, 0, //
        255, 255, 255, 0, //
        10, 20, 30, 128, //
    ];
    assert!(bleed_transparent_rgb(&mut row, 4, 1));
    assert_eq!(
        &row[0..4],
        &[255, 65, 120, 255],
        "visible pixels are untouched"
    );
    assert_eq!(
        &row[4..8],
        &[255, 65, 120, 0],
        "edge texel takes the neighbour colour"
    );
    assert_eq!(&row[8..12], &[10, 20, 30, 0], "alpha stays 0");
    assert_eq!(&row[12..16], &[10, 20, 30, 128]);

    // Two visible neighbours: alpha-weighted average.
    let mut mixed = vec![
        200, 0, 0, 255, //
        0, 0, 0, 0, //
        0, 0, 200, 85, //
    ];
    assert!(bleed_transparent_rgb(&mut mixed, 3, 1));
    assert_eq!(&mixed[4..8], &[150, 0, 50, 0]);

    // A transparent texel with no visible neighbour keeps its colour.
    let mut far = vec![
        255, 0, 0, 255, //
        1, 2, 3, 0, //
        4, 5, 6, 0, //
    ];
    assert!(bleed_transparent_rgb(&mut far, 3, 1));
    assert_eq!(&far[8..12], &[4, 5, 6, 0]);

    // Wrong buffer size: nothing happens.
    let mut short = vec![0u8; 7];
    assert!(!bleed_transparent_rgb(&mut short, 2, 1));
    assert_eq!(short, vec![0u8; 7]);
}

/// Large images are processed in parallel strips; the result must match the reference,
/// including texels on strip boundaries.
#[test]
fn alpha_bleed_parallel_matches_reference() {
    let (w, h) = (1031usize, 1027usize);
    let mut rgba = vec![0u8; w * h * 4];
    let mut seed = 0x2545_f491_u32;
    for px in rgba.chunks_mut(4) {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        let [r, g, b, a] = seed.to_le_bytes();
        // About a third visible, with every alpha level, the rest transparent white.
        if a % 3 == 0 {
            px.copy_from_slice(&[r, g, b, a | 1]);
        } else {
            px.copy_from_slice(&[255, 255, 255, 0]);
        }
    }
    let expected = bleed_reference(&rgba, w, h);
    assert!(bleed_transparent_rgb(&mut rgba, w as u32, h as u32));
    assert!(
        rgba == expected,
        "parallel bleed differs from the reference"
    );
}

/// Filtered textures are bled when prepared; pixel art (nearest sampling) keeps its exact data.
#[test]
fn prepare_texture_bleeds_filtered_textures_but_not_pixel_art() {
    let bytes = asset_bytes(ODD_PNG);
    let source = decode_rgba(ODD_PNG);
    let (w, h) = (source.width(), source.height());
    let src = source.data.clone().expect("rgba");
    let mut bled = src.clone();
    assert!(bleed_transparent_rgb(&mut bled, w, h));
    assert_ne!(
        bled, src,
        "fixture must have transparent texels next to visible ones"
    );

    let filtered = prepare_texture(
        ODD_PNG,
        &bytes,
        TextureLoad::plain(false),
        TextureEncoding::Rgba8,
        None,
    )
    .expect("prepare filtered");
    assert_eq!(filtered.image.data.as_deref(), Some(&bled[..]));

    let pixel = prepare_texture(
        ODD_PNG,
        &bytes,
        TextureLoad::plain(true),
        TextureEncoding::Rgba8,
        None,
    )
    .expect("prepare pixel art");
    assert_eq!(pixel.image.data.as_deref(), Some(&src[..]));
}

#[test]
fn halo_softening_recolours_faint_texels_next_to_opaque_ones() {
    // A capsule edge: far glow, near glow, half covered edge, opaque dark.
    let mut row = vec![
        64, 191, 255, 6, 64, 191, 255, 8, 28, 32, 54, 193, 29, 31, 53, 255,
    ];
    let before = row.clone();
    assert!(soften_halo_edges(&mut row, 4, 1));
    // Halfway between the glow and the edge the filter now finds a dark colour.
    assert!(
        row[4] < 40 && row[5] < 50 && row[6] < 80,
        "{:?}",
        &row[4..8]
    );
    assert_eq!(row[7], 8, "alpha is kept");
    assert_eq!(row[..4], before[..4], "glow away from the edge is kept");
    assert_eq!(row[8..], before[8..], "opaque texels are kept");
    assert!(!soften_halo_edges(&mut row, 3, 1));
}

#[test]
fn a_texture_that_finishes_after_quitting_still_has_a_server() {
    use crate::core::render::texture_quality::TextureQualityPlugin;
    use std::sync::{Arc, mpsc};
    use std::time::Duration;

    #[derive(Asset, TypePath)]
    struct Marked {
        _mark: Arc<()>,
    }

    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default(), TextureQualityPlugin))
        .init_asset::<Marked>();
    app.update();

    let mark = Arc::new(());
    let (finish, wait) = mpsc::channel::<()>();
    let in_task = Arc::clone(&mark);
    let handle = app.world().resource::<AssetServer>().add_async(async move {
        let _ = wait.recv();
        Ok::<Marked, std::io::Error>(Marked { _mark: in_task })
    });
    drop(handle);
    drop(app);
    finish.send(()).expect("the task is waiting");
    // Without a server the send fails, the task panics and the asset is dropped with it.
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(Arc::strong_count(&mark), 2);
}

/// 727x234 RGBA sprite, big enough for `Low` to halve it.
const LARGE_PNG: &str = "ui/loading/mic-stand.png";

#[test]
fn downscaling_averages_the_covered_area_weighted_by_alpha() {
    // 4x2 to 2x1: opaque red next to transparent white, then only transparent texels.
    let rgba = [
        [200, 0, 0, 255],
        [255, 255, 255, 0],
        [10, 20, 30, 0],
        [10, 20, 30, 0],
        [200, 0, 0, 255],
        [255, 255, 255, 0],
        [10, 20, 30, 0],
        [10, 20, 30, 0],
    ]
    .concat();
    assert_eq!(
        downscale_rgba(&rgba, (4, 2), (2, 1)),
        Some(vec![200, 0, 0, 128, 10, 20, 30, 0])
    );
    // 3x1 to 2x1: the middle texel counts half in each output texel.
    let rgba = [[0, 0, 0, 255], [90, 90, 90, 255], [180, 180, 180, 255]].concat();
    assert_eq!(
        downscale_rgba(&rgba, (3, 1), (2, 1)),
        Some(vec![30, 30, 30, 255, 150, 150, 150, 255])
    );
    assert_eq!(downscale_rgba(&rgba, (2, 1), (1, 1)), None, "wrong size");
    assert_eq!(downscale_rgba(&rgba, (3, 1), (4, 1)), None, "never grows");
}

/// `Low` uploads a quarter of the pixels, while the image keeps declaring the size that atlas
/// layouts and sprites use.
#[test]
fn low_quality_halves_the_pixels_but_not_the_declared_size() {
    let prepare = |path: &str, opts, encoding| {
        prepare_texture(path, &asset_bytes(path), opts, encoding, None)
            .expect("prepare")
            .image
    };
    let len = |image: &Image| image.data.as_ref().map_or(0, Vec::len);

    // An atlas is padded to a multiple of 8, so frames shrink by exactly 2.
    let atlas = prepare(
        LARGE_PNG,
        TextureLoad::atlas(false),
        TextureEncoding::HalfBc3,
    );
    assert!(is_reduced(&atlas));
    assert_eq!((atlas.width(), atlas.height()), (728, 240));
    assert_eq!(
        atlas.texture_descriptor.format,
        TextureFormat::Bc3RgbaUnormSrgb
    );
    assert_eq!(len(&atlas), 364 * 120);

    // Sprites that draw the whole image read its size: it is the real one, never padded.
    let plain = prepare(LARGE_PNG, TextureLoad::PLAIN, TextureEncoding::HalfBc3);
    assert!(is_reduced(&plain));
    assert_eq!((plain.width(), plain.height()), (727, 234));
    assert_eq!(len(&plain), 364 * 120);

    // Without BC support it still takes a quarter of the memory.
    let rgba = prepare(LARGE_PNG, TextureLoad::PLAIN, TextureEncoding::HalfRgba8);
    assert!(is_reduced(&rgba));
    assert_eq!((rgba.width(), rgba.height()), (727, 234));
    assert_eq!(
        rgba.texture_descriptor.format,
        TextureFormat::Rgba8UnormSrgb
    );
    let full = prepare(LARGE_PNG, TextureLoad::PLAIN, TextureEncoding::Rgba8);
    assert!(!is_reduced(&full));
    let mut expected = downscale_rgba(
        full.data.as_deref().expect("pixels"),
        (727, 234),
        (364, 120),
    )
    .expect("downscale");
    assert!(bleed_transparent_rgb(&mut expected, 364, 120));
    assert!(rgba.data == Some(expected), "not the halved source pixels");

    // Small textures and the other qualities keep every pixel.
    const { assert!(32 * 32 < HALF_MIN_PIXELS) };
    let small = prepare(EVEN_PNG, TextureLoad::PLAIN, TextureEncoding::HalfBc3);
    assert!(!is_reduced(&small));
    assert_eq!(len(&small), 32 * 32);
    let compressed = prepare(LARGE_PNG, TextureLoad::atlas(false), TextureEncoding::Bc3);
    assert!(!is_reduced(&compressed));
    assert_eq!(len(&compressed), 728 * 236);
}

#[test]
fn low_quality_has_its_own_cache_entries() {
    let dir = temp_cache_dir("low");
    let bytes = asset_bytes(LARGE_PNG);
    let prepare = |encoding| {
        prepare_texture(LARGE_PNG, &bytes, TextureLoad::PLAIN, encoding, Some(&dir))
            .expect("prepare")
    };
    let atlas = TextureLoad::atlas(false);
    prepare_texture(LARGE_PNG, &bytes, atlas, TextureEncoding::Bc3, Some(&dir)).expect("prepare");
    let first = prepare(TextureEncoding::HalfBc3);
    assert_eq!(first.from, PreparedFrom::Encoded, "not the Compressed one");
    let second = prepare(TextureEncoding::HalfBc3);
    assert_eq!(second.from, PreparedFrom::Cache);
    assert!(is_reduced(&second.image));
    assert_eq!(first.image.data, second.image.data);
    assert_eq!(
        first.image.texture_descriptor,
        second.image.texture_descriptor
    );
    let _ = std::fs::remove_dir_all(&dir);
}
