//! Sprites that leave out the transparent parts of their picture.

use std::io::Write;
use std::path::PathBuf;

use bevy::asset::RenderAssetUsages;
use bevy::image::ImageSampler;
use bevy::mesh::{Indices, VertexAttributeValues};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::sprite_render::SpriteMaterial;
use flate2::{Compression, Crc, write::ZlibEncoder};

use crate::core::render::sprite_trim::{GRID, TrimmedSprite, VisibleCells, trim_sprites};
use crate::core::render::texture_quality::{
    TextureEncoding, TextureLoad, bc3_image, encode_bc3, load_texture, prepare_texture,
    visible_cells, visible_cells_of,
};
use crate::play::shaders::material::FunkinSpriteMaterial;

fn picture(width: u32, height: u32, alpha: impl Fn(u32, u32) -> u8) -> Image {
    let data = (0..height)
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .flat_map(|(x, y)| [200, 100, 50, alpha(x, y)])
        .collect();
    Image::new(
        Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        data,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    )
}

/// `image` as a PNG file.
fn png(image: &Image) -> Vec<u8> {
    let (width, height) = (image.width(), image.height());
    let pixels = image.data.as_deref().expect("pixels");
    let mut lines = ZlibEncoder::new(Vec::new(), Compression::fast());
    for line in pixels.chunks_exact(width as usize * 4) {
        lines.write_all(&[0]).expect("filter");
        lines.write_all(line).expect("line");
    }
    let mut header = [width.to_be_bytes(), height.to_be_bytes()].concat();
    header.extend([8, 6, 0, 0, 0]);
    let mut file = b"\x89PNG\r\n\x1a\n".to_vec();
    for (kind, body) in [
        (b"IHDR", header),
        (b"IDAT", lines.finish().expect("compress")),
        (b"IEND", Vec::new()),
    ] {
        let mut crc = Crc::new();
        crc.update(kind);
        crc.update(&body);
        file.extend((body.len() as u32).to_be_bytes());
        file.extend(kind);
        file.extend(&body);
        file.extend(crc.sum().to_be_bytes());
    }
    file
}

fn count(cells: VisibleCells) -> u32 {
    cells.0.iter().map(|row| row.count_ones()).sum()
}

/// Fails unless every visible texel, and the ones around it, are in a marked cell.
fn assert_covers(cells: VisibleCells, width: u32, height: u32, alpha: impl Fn(u32, u32) -> u8) {
    for y in 0..height {
        for x in 0..width {
            if alpha(x, y) == 0 {
                continue;
            }
            for (nx, ny) in [
                (x.saturating_sub(1), y),
                ((x + 1).min(width - 1), y),
                (x, y.saturating_sub(1)),
                (x, (y + 1).min(height - 1)),
            ] {
                // Both ends of the texel: a cell's edge can cross it.
                for (ex, ey) in [(0, 0), (1, 1)] {
                    let cell = |at: u32, end: u32, size: u32| {
                        ((at + end) as usize * GRID).div_ceil(size as usize) - end as usize
                    };
                    let cx = if ex == 0 {
                        nx as usize * GRID / width as usize
                    } else {
                        cell(nx, 1, width)
                    };
                    let cy = if ey == 0 {
                        ny as usize * GRID / height as usize
                    } else {
                        cell(ny, 1, height)
                    };
                    assert!(
                        cells.0[cy] >> cx & 1 == 1,
                        "texel {x},{y} needs cell {cx},{cy} of a {width}x{height} picture"
                    );
                }
            }
        }
    }
}

#[test]
fn cells_cover_everything_visible_and_little_else() {
    // Sizes that do not divide evenly in cells too.
    for (width, height) in [(512, 512), (1031, 337), (300, 999)] {
        // Two curtains and a faint dot.
        let alpha = move |x: u32, y: u32| {
            let curtain = x < width / 10 || x > width - width / 10;
            let dot = (x, y) == (width / 2, height / 3);
            if curtain { 255 } else { u8::from(dot) }
        };
        let cells = visible_cells(&picture(width, height, alpha)).expect("mostly empty");
        assert_covers(cells, width, height, alpha);
        let drawn = count(cells) as f32 / (GRID * GRID) as f32;
        assert!(drawn < 0.3, "{width}x{height} draws {drawn}");
    }
}

#[test]
fn pictures_without_much_to_leave_out_keep_the_quad() {
    assert_eq!(visible_cells(&picture(512, 512, |_, _| 255)), None);
    // One empty row of cells is not worth a mesh of its own.
    let row = |_: u32, y: u32| if y < 32 { 0 } else { 255 };
    assert_eq!(visible_cells(&picture(512, 512, row)), None);
    // Nothing visible at all, and a small picture.
    assert_eq!(visible_cells(&picture(512, 512, |_, _| 0)), None);
    let half = |x: u32, _: u32| if x < 32 { 0 } else { 255 };
    assert_eq!(visible_cells(&picture(64, 64, half)), None);
    // Pixels that are gone, or do not match the size.
    let mut image = picture(512, 512, half);
    image.data = None;
    assert_eq!(visible_cells(&image), None);
    image.data = Some(vec![0; 16]);
    assert_eq!(visible_cells(&image), None);
}

#[test]
fn compressed_textures_give_the_same_cells() {
    let alpha = |x: u32, y: u32| {
        let (dx, dy) = (x as i32 - 256, y as i32 - 400);
        // A disc with a soft edge.
        (100 - ((dx * dx + dy * dy) as f32).sqrt() as i32).clamp(0, 25) as u8 * 10
    };
    let plain = picture(512, 512, alpha);
    let expected = visible_cells(&plain).expect("a disc");
    let blocks = encode_bc3(plain.data.as_deref().expect("pixels"), 512, 512).expect("encode");
    let packed = visible_cells(&bc3_image(blocks, 512, 512, ImageSampler::Default)).expect("disc");
    for (y, (packed, plain)) in packed.0.iter().zip(expected.0).enumerate() {
        assert_eq!(packed & plain, plain, "row {y} lost a cell");
    }
    assert!(count(packed) <= count(expected) + 8);
}

#[test]
fn halved_textures_are_read_at_their_uploaded_size() {
    let alpha = |x: u32, _: u32| if x < 200 { 255 } else { 0 };
    let bytes = png(&picture(1000, 600, alpha));
    for encoding in [
        TextureEncoding::Rgba8,
        TextureEncoding::Bc3,
        TextureEncoding::HalfRgba8,
        TextureEncoding::HalfBc3,
    ] {
        let prepared =
            prepare_texture("a.png", &bytes, TextureLoad::PLAIN, encoding, None).expect("prepare");
        let cells = visible_cells(&prepared.image).expect("a fifth of it is visible");
        assert_covers(cells, 1000, 600, alpha);
        assert!(count(cells) <= 5 * GRID as u32, "{encoding:?}: {cells:?}");
    }
}

/// A shape with a hole, a separate island and a diagonal.
const SHAPE: VisibleCells = VisibleCells([
    0b0000_0000_0000_1111,
    0b0000_0000_0000_1001,
    0b0000_0000_0000_1111,
    0,
    0b1000_0000_0000_0000,
    0b0100_0000_0000_0000,
    0b0010_0000_0000_0000,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0b1111_1111_1111_1111,
    0b1111_1111_1111_1111,
]);

#[test]
fn rectangles_cover_each_cell_once_and_share_whole_edges() {
    let rectangles = SHAPE.rectangles();
    let mut covered = [[0; GRID]; GRID];
    for &[left, top, right, bottom] in &rectangles {
        for row in &mut covered[top..bottom] {
            for cell in &mut row[left..right] {
                *cell += 1;
            }
        }
    }
    for (y, row) in covered.iter().enumerate() {
        for (x, times) in row.iter().enumerate() {
            assert_eq!(*times, i32::from(SHAPE.0[y] >> x & 1), "cell {x},{y}");
        }
    }
    // No corner of one lies inside the edge of another.
    for &[left, top, right, bottom] in &rectangles {
        for &[l, t, r, b] in &rectangles {
            for (x, y) in [(l, t), (r, t), (l, b), (r, b)] {
                let on_side = (x == left || x == right) && top < y && y < bottom;
                let on_top = (y == top || y == bottom) && left < x && x < right;
                assert!(!on_side && !on_top);
            }
        }
    }
}

#[test]
fn the_mesh_is_part_of_the_unit_quad_with_its_uvs() {
    let mesh = SHAPE.mesh();
    let Some(VertexAttributeValues::Float32x3(positions)) =
        mesh.attribute(Mesh::ATTRIBUTE_POSITION)
    else {
        panic!("positions");
    };
    let Some(VertexAttributeValues::Float32x2(uvs)) = mesh.attribute(Mesh::ATTRIBUTE_UV_0) else {
        panic!("uvs");
    };
    for ([x, y, z], [u, v]) in positions.iter().zip(uvs) {
        assert_eq!([*x, *y, *z], [u - 0.5, 0.5 - v, 0.0]);
    }
    let Some(Indices::U32(indices)) = mesh.indices() else {
        panic!("indices");
    };
    let mut area = 0.0;
    for triangle in indices.as_chunks::<3>().0 {
        let [a, b, c] = triangle.map(|i| Vec3::from(positions[i as usize]));
        let turn = (b - a).cross(c - a).z;
        assert!(turn > 0.0, "counter-clockwise, as Bevy's quad");
        area += turn / 2.0;
    }
    let cells = count(SHAPE) as f32 / (GRID * GRID) as f32;
    assert!((area - cells).abs() < 1e-6);
}

#[test]
fn flips_mirror_the_cells() {
    let corner = VisibleCells(std::array::from_fn(|y| u16::from(y == 0)));
    assert_eq!(corner.flipped(false, false), corner);
    assert_eq!(corner.flipped(true, false).0[0], 1 << (GRID - 1));
    assert_eq!(corner.flipped(false, true).0[GRID - 1], 1);
    assert_eq!(SHAPE.flipped(true, true).flipped(true, true), SHAPE);
}

/// A folder that is deleted with it.
struct TempFolder(PathBuf);

impl Drop for TempFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// An app whose assets are a new folder with `wide.png`.
fn app_with_texture() -> (App, TempFolder) {
    let dir = std::env::temp_dir().join(format!("heaven-sprite-trim-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp folder");
    let dir = TempFolder(dir);
    let bytes = png(&picture(512, 512, |x, _| if x < 100 { 255 } else { 0 }));
    std::fs::write(dir.0.join("wide.png"), bytes).expect("write a PNG");
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin {
            file_path: dir.0.to_string_lossy().into_owned(),
            ..default()
        },
        ImagePlugin::default(),
    ))
    .init_asset::<Mesh>()
    .add_systems(PostUpdate, trim_sprites);
    (app, dir)
}

#[test]
fn sprites_get_their_mesh_once_loaded_and_the_quad_back_for_a_shader() {
    let (mut app, _dir) = app_with_texture();
    let texture = load_texture(
        app.world().resource::<AssetServer>(),
        "wide.png",
        TextureLoad::PLAIN,
    );
    let quad = app
        .world_mut()
        .resource_mut::<Assets<Mesh>>()
        .add(Rectangle::default());
    let sprite = Sprite::from_image(texture.clone());
    let spawn =
        |app: &mut App, sprite: Sprite| app.world_mut().spawn((sprite, Mesh2d(quad.clone()))).id();
    let plain = spawn(&mut app, sprite.clone());
    let twin = spawn(&mut app, sprite.clone());
    let flipped = spawn(
        &mut app,
        Sprite {
            flip_x: true,
            ..sprite.clone()
        },
    );
    let part = spawn(
        &mut app,
        Sprite {
            rect: Some(Rect::new(0.0, 0.0, 9.0, 9.0)),
            ..sprite.clone()
        },
    );
    let mesh = |app: &App, entity| app.world().get::<Mesh2d>(entity).expect("mesh").0.clone();

    let started = std::time::Instant::now();
    while app.world().get::<TrimmedSprite>(plain).is_none() {
        assert!(started.elapsed().as_secs() < 30, "the texture never loaded");
        app.update();
        std::thread::yield_now();
    }
    let slot = visible_cells_of(&texture).expect("a texture of this module");
    assert!(slot.get().is_some_and(Option::is_some));
    assert_ne!(mesh(&app, plain), quad);
    assert_eq!(mesh(&app, plain), mesh(&app, twin), "one mesh for both");
    assert_ne!(mesh(&app, flipped), quad);
    assert_ne!(mesh(&app, flipped), mesh(&app, plain));
    assert_eq!(mesh(&app, part), quad);

    // Nothing changes while the sprites stay as they are.
    app.update();
    assert!(
        !app.world()
            .entity(plain)
            .get_ref::<Mesh2d>()
            .expect("mesh")
            .is_changed()
    );

    // A shader may draw outside of the picture.
    let shader = SpriteMaterial::<FunkinSpriteMaterial>(Handle::default());
    app.world_mut().entity_mut(plain).insert(shader);
    app.update();
    assert_eq!(mesh(&app, plain), quad);
    assert!(app.world().get::<TrimmedSprite>(plain).is_none());
    // Without it, trimmed again as soon as the sprite changes, as Bevy restores its material.
    app.world_mut()
        .entity_mut(plain)
        .remove::<SpriteMaterial<FunkinSpriteMaterial>>();
    app.world_mut()
        .get_mut::<Sprite>(plain)
        .expect("sprite")
        .set_changed();
    app.update();
    assert_eq!(mesh(&app, plain), mesh(&app, twin));

    // Another picture, with nothing known about it.
    app.world_mut()
        .get_mut::<Sprite>(twin)
        .expect("sprite")
        .image = Handle::default();
    app.update();
    assert_eq!(mesh(&app, twin), quad);
}

/// Draws stage pictures as a song does: a turned, zoomed world under two more cameras, one of them
/// over a part of the window. Returns the pixels.
fn draw_stage(shared_output: bool, trim: bool) -> Vec<u8> {
    use bevy::camera::{RenderTarget, Viewport};
    use bevy::render::RenderPlugin;
    use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};

    use crate::core::render::compositing::SrgbCompositingPlugin;
    use crate::core::render::shared_output::SharedOutputPlugin;
    use crate::core::render::sprite_trim::SpriteTrimPlugin;

    #[derive(Resource, Default)]
    struct Shot(Option<Vec<u8>>);

    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .set(WindowPlugin {
                primary_window: None,
                ..default()
            })
            .set(AssetPlugin {
                file_path: concat!(env!("CARGO_MANIFEST_DIR"), "/assets").to_string(),
                ..default()
            })
            .set(RenderPlugin {
                synchronous_pipeline_compilation: true,
                ..default()
            })
            .disable::<bevy::winit::WinitPlugin>()
            .disable::<bevy::log::LogPlugin>(),
    )
    .add_plugins(SrgbCompositingPlugin)
    .init_resource::<Shot>();
    if shared_output {
        app.add_plugins(SharedOutputPlugin);
    }
    if trim {
        app.add_plugins(SpriteTrimPlugin);
    }
    app.finish();
    app.cleanup();

    let mut target = picture(1280, 720, |_, _| 0);
    target.texture_descriptor.usage |=
        bevy::render::render_resource::TextureUsages::RENDER_ATTACHMENT
            | bevy::render::render_resource::TextureUsages::COPY_SRC;
    let target = app.world_mut().resource_mut::<Assets<Image>>().add(target);
    let part = Viewport {
        physical_position: UVec2::new(900, 60),
        physical_size: UVec2::new(300, 200),
        ..default()
    };
    for (order, viewport) in [(0, None), (10, None), (20, Some(part))] {
        let mut transform = Transform::default();
        if order == 0 {
            transform.rotation = Quat::from_rotation_z(0.07);
            transform.scale = Vec3::splat(1.13);
        }
        app.world_mut().spawn((
            Camera2d,
            Camera {
                order,
                viewport,
                clear_color: if order == 0 {
                    ClearColorConfig::Custom(Color::srgb(0.2, 0.5, 0.4))
                } else {
                    ClearColorConfig::None
                },
                ..default()
            },
            RenderTarget::Image(target.clone().into()),
            Msaa::Off,
            transform,
            bevy::camera::visibility::RenderLayers::layer(order as usize),
        ));
    }

    let stages = "gameplay/stages";
    let server = app.world().resource::<AssetServer>().clone();
    let mut waiting = Vec::new();
    for (path, layer, at, scale, flip, alpha) in [
        (
            "mainStage/stage-front.png",
            0,
            Vec3::new(0.0, -200.3, 1.0),
            0.83,
            (false, false),
            1.0,
        ),
        (
            "tankmanBattlefield/tank-ground.png",
            0,
            Vec3::new(33.7, 10.2, 2.0),
            0.91,
            (true, false),
            1.0,
        ),
        (
            "tankmanBattlefield/tank-buildings.png",
            0,
            Vec3::new(-70.1, 90.9, 3.0),
            1.37,
            (false, true),
            0.6,
        ),
        (
            "mainStage/stage-curtains.png",
            10,
            Vec3::new(0.4, 0.3, 4.0),
            0.55,
            (true, true),
            0.9,
        ),
        (
            "tankmanBattlefield/tank-buildings.png",
            20,
            Vec3::new(0.0, 0.0, 5.0),
            0.31,
            (false, false),
            1.0,
        ),
    ] {
        let image = load_texture(&server, format!("{stages}/{path}"), TextureLoad::PLAIN);
        waiting.push(image.clone());
        app.world_mut().spawn((
            Sprite {
                image,
                flip_x: flip.0,
                flip_y: flip.1,
                color: Color::WHITE.with_alpha(alpha),
                ..default()
            },
            Transform::from_translation(at).with_scale(Vec3::splat(scale)),
            bevy::camera::visibility::RenderLayers::layer(layer),
        ));
    }

    let started = std::time::Instant::now();
    while !waiting.iter().all(|image| server.is_loaded(image)) {
        assert!(
            started.elapsed().as_secs() < 60,
            "the pictures never loaded"
        );
        app.update();
    }
    for _ in 0..5 {
        app.update();
    }
    let mut trimmed = app.world_mut().query::<&TrimmedSprite>();
    // The floor of the main stage has nothing to leave out.
    let expected = if trim { waiting.len() - 1 } else { 0 };
    assert_eq!(trimmed.iter(app.world()).count(), expected);
    app.world_mut().spawn(Screenshot::image(target)).observe(
        |shot: On<ScreenshotCaptured>, mut out: ResMut<Shot>| out.0 = shot.image.data.clone(),
    );
    loop {
        assert!(started.elapsed().as_secs() < 90, "no picture came back");
        app.update();
        if let Some(pixels) = app.world_mut().resource_mut::<Shot>().0.take() {
            return pixels;
        }
    }
}

#[test]
#[ignore = "needs a GPU; run with `cargo test-all`"]
fn the_picture_is_the_same_with_and_without_the_optimisations() {
    let plain = draw_stage(false, false);
    assert_eq!(plain.len(), 1280 * 720 * 4);
    let colours: std::collections::HashSet<_> = plain.as_chunks::<4>().0.iter().collect();
    assert!(colours.len() > 1000, "the stage was drawn");

    assert!(plain == draw_stage(true, false), "one copy, same picture");

    let trimmed = draw_stage(true, true);
    assert_eq!(plain.len(), trimmed.len());
    let differences = || {
        let pairs = plain.iter().zip(&trimmed);
        pairs.map(|(a, b)| a.abs_diff(*b)).filter(|d| *d > 0)
    };
    let (count, worst) = (differences().count(), differences().max().unwrap_or(0));
    // A turned and scaled picture is sampled between texels, and the GPU rounds that position
    // along each triangle, so a few values may move by a step or two of 255.
    assert!(
        worst <= 2 && count < plain.len() / 1000,
        "{count} values differ, by {worst} at most"
    );
}
