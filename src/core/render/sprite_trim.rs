//! Leaves the empty parts of large pictures out of what the GPU draws.
//!
//! Stage pictures are often mostly transparent: a curtain at each side, a tank at the bottom.
//! Blending a transparent pixel changes nothing but costs as much as a visible one. When a texture
//! is prepared it is divided in [`GRID`]x[`GRID`] cells and the ones with something in them are
//! noted ([`VisibleCells`]); sprites that show the whole texture then get a mesh with only those
//! cells instead of Bevy's full quad.
//!
//! Only the mesh changes. It covers its part of the same unit square with the same UVs, so the
//! `Sprite`, its size, anchor, transform and bounds stay as they were. Sprites with a shader keep
//! the full quad, because a shader may draw where the picture is empty.

use std::collections::HashMap;

use bevy::asset::{AssetEventSystems, AssetId, RenderAssetUsages};
use bevy::ecs::entity::EntityHashSet;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use bevy::render::render_resource::TextureFormat;
use bevy::sprite::SpriteAlphaMode;
use bevy::sprite_render::{
    SpriteMaterial, SpriteMeshMaterial, check_entities_needing_specialization,
};

use super::texture_quality::visible_cells_of;
use crate::play::shaders::material::FunkinSpriteMaterial;

/// Cells per side.
pub(crate) const GRID: usize = 16;
/// Smaller pictures cost little to draw, and share one quad so that Bevy can batch them.
const MIN_PIXELS: u64 = 256 * 256;
/// Empty cells that make a mesh of its own worth it (an eighth).
const MIN_EMPTY_CELLS: u32 = (GRID * GRID / 8) as u32;

/// The cells of a texture that have a visible texel in them, or right next to them, which linear
/// filtering would mix in. Bit `x` of row `y`, from the top left.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct VisibleCells(pub(crate) [u16; GRID]);

impl VisibleCells {
    /// Reads the pixels of `image` as they will be uploaded. `None` when every cell is needed, or
    /// too few are empty, or the format is not one [`super::texture_quality`] produces.
    pub(crate) fn of(image: &Image, uploaded: (u32, u32)) -> Option<Self> {
        if u64::from(image.width()) * u64::from(image.height()) < MIN_PIXELS {
            return None;
        }
        let (width, height) = (uploaded.0 as usize, uploaded.1 as usize);
        let data = image.data.as_deref()?;
        let cells = match image.texture_descriptor.format {
            TextureFormat::Rgba8UnormSrgb | TextureFormat::Rgba8Unorm => {
                if data.len() != width.checked_mul(height)?.checked_mul(4)? {
                    return None;
                }
                Self::from_visible(width, height, |x, y| {
                    data.get((y * width + x) * 4 + 3) != Some(&0)
                })
            }
            TextureFormat::Bc3RgbaUnormSrgb => {
                let (columns, rows) = (width / 4, height / 4);
                if data.len() != columns.checked_mul(rows)?.checked_mul(16)? {
                    return None;
                }
                let blocks = data.as_chunks::<16>().0;
                // Whole blocks: close enough, as a cell is many of them.
                Self::from_visible(columns, rows, |x, y| {
                    blocks
                        .get(y * columns + x)
                        .is_none_or(|block| !bc3_block_is_transparent(block))
                })
            }
            _ => return None,
        };
        let empty = cells.0.iter().map(|row| row.count_zeros()).sum::<u32>();
        let nothing = empty as usize == GRID * GRID;
        (empty >= MIN_EMPTY_CELLS && !nothing).then_some(cells)
    }

    /// Marks, for each visible texel, the cells within one texel of it.
    fn from_visible(width: usize, height: usize, visible: impl Fn(usize, usize) -> bool) -> Self {
        // Cells that the texels `t - 1 ..= t + 1` touch.
        let touched = |t: usize, size: usize| {
            let first = t.saturating_sub(1) * GRID / size;
            let last = ((t + 2).min(size) * GRID).div_ceil(size) - 1;
            (first, last)
        };
        let columns: Vec<u16> = (0..width)
            .map(|x| {
                let (first, last) = touched(x, width);
                (first..=last).fold(0, |bits, cell| bits | 1 << cell)
            })
            .collect();
        let mut cells = [0u16; GRID];
        for y in 0..height {
            let (first, last) = touched(y, height);
            let rows = &mut cells[first..=last];
            if rows.iter().all(|row| *row == u16::MAX) {
                continue;
            }
            let row = columns
                .iter()
                .enumerate()
                .filter(|(x, _)| visible(*x, y))
                .fold(0, |bits, (_, cells)| bits | cells);
            for cells in rows {
                *cells |= row;
            }
        }
        Self(cells)
    }

    /// The cells as they lie on screen for a flipped sprite: the shader flips the UVs, not the
    /// mesh.
    pub(crate) fn flipped(self, x: bool, y: bool) -> Self {
        let mut rows = self.0;
        if x {
            rows = rows.map(u16::reverse_bits);
        }
        if y {
            rows.reverse();
        }
        Self(rows)
    }

    /// Splits the visible area in rectangles `[left, top, right, bottom]`, in cells. All of them
    /// come from one uneven grid, so neighbours share whole edges: an edge that ended halfway
    /// along another could leave a gap of a pixel when the sprite is turned.
    pub(crate) fn rectangles(self) -> Vec<[usize; 4]> {
        let cell = |x: usize, y: usize| self.0[y] >> x & 1 == 1;
        let columns: Vec<usize> = std::iter::once(0)
            .chain((1..GRID).filter(|&x| (0..GRID).any(|y| cell(x - 1, y) != cell(x, y))))
            .chain(std::iter::once(GRID))
            .collect();
        let rows: Vec<usize> = std::iter::once(0)
            .chain((1..GRID).filter(|&y| self.0[y - 1] != self.0[y]))
            .chain(std::iter::once(GRID))
            .collect();
        rows.windows(2)
            .flat_map(|r| columns.windows(2).map(move |c| [c[0], r[0], c[1], r[1]]))
            .filter(|&[left, top, ..]| cell(left, top))
            .collect()
    }

    /// The visible part of Bevy's sprite quad: the unit square around the origin.
    pub(crate) fn mesh(self) -> Mesh {
        let at = |cell: usize| cell as f32 / GRID as f32;
        let mut positions = Vec::new();
        let mut uvs = Vec::new();
        let mut indices: Vec<u32> = Vec::new();
        for [left, top, right, bottom] in self.rectangles() {
            let first = positions.len() as u32;
            for (x, y) in [(left, top), (left, bottom), (right, bottom), (right, top)] {
                positions.push([at(x) - 0.5, 0.5 - at(y), 0.0]);
                uvs.push([at(x), at(y)]);
            }
            indices.extend([0, 1, 2, 0, 2, 3].map(|corner| first + corner));
        }
        Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::RENDER_WORLD,
        )
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
        .with_inserted_indices(Indices::U32(indices))
    }
}

/// Whether the 16 texels of a BC3 block have alpha 0: two alpha values, then 16 indices of 3 bits.
fn bc3_block_is_transparent(block: &[u8; 16]) -> bool {
    let [a0, a1, i0, i1, i2, i3, i4, i5, ..] = *block;
    let indices = u64::from_le_bytes([i0, i1, i2, i3, i4, i5, 0, 0]);
    (0..16).all(|texel| match indices >> (texel * 3) & 7 {
        0 => a0 == 0,
        1 => a1 == 0,
        // With `a0 <= a1` the last two indices are fully transparent and fully opaque.
        6 if a0 <= a1 => true,
        7 if a0 <= a1 => false,
        _ => a0 == 0 && a1 == 0,
    })
}

pub struct SpriteTrimPlugin;

impl Plugin for SpriteTrimPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            PostUpdate,
            trim_sprites
                // A new mesh reaches the GPU in the frame that first draws it.
                .before(AssetEventSystems)
                .before(check_entities_needing_specialization::<SpriteMeshMaterial>),
        );
    }
}

/// A sprite drawn with fewer cells than its whole picture.
#[derive(Component)]
pub(crate) struct TrimmedSprite {
    /// Bevy's quad, to put back.
    quad: Handle<Mesh>,
    /// The mesh in its place.
    trimmed: Handle<Mesh>,
}

/// The mesh made for each set of cells: sprites of the same picture share one.
type TrimMeshes = HashMap<VisibleCells, AssetId<Mesh>>;

/// Gives each sprite the mesh of what it shows, when it changes or its texture finishes loading.
#[allow(clippy::type_complexity)] // One query over what decides a sprite's mesh.
pub(crate) fn trim_sprites(
    mut commands: Commands,
    mut sprites: Query<(
        Entity,
        Ref<Sprite>,
        &mut Mesh2d,
        Option<&TrimmedSprite>,
        Has<SpriteMaterial<FunkinSpriteMaterial>>,
    )>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut made: Local<TrimMeshes>,
    mut loading: Local<EntityHashSet>,
) {
    for (entity, sprite, mut mesh, trimmed, has_shader) in &mut sprites {
        let shows_whole_picture = !has_shader
            && sprite.texture_atlas.is_none()
            && sprite.rect.is_none()
            && sprite.image_mode == SpriteImageMode::Auto
            && sprite.alpha_mode == SpriteAlphaMode::Blend;
        if !shows_whole_picture {
            if let Some(trimmed) = trimmed {
                // Bevy or a menu may have given it another mesh since: that one stays.
                if mesh.0 == trimmed.trimmed {
                    mesh.0 = trimmed.quad.clone();
                }
                commands.entity(entity).remove::<TrimmedSprite>();
            }
            continue;
        }
        if !sprite.is_changed() && !mesh.is_changed() && !loading.contains(&entity) {
            continue;
        }
        let cells = match visible_cells_of(&sprite.image) {
            None => None,
            Some(slot) => match slot.get() {
                Some(cells) => *cells,
                None => {
                    loading.insert(entity);
                    None
                }
            },
        };
        let cells = cells.map(|cells| cells.flipped(sprite.flip_x, sprite.flip_y));
        let quad = match trimmed {
            Some(trimmed) if mesh.0 == trimmed.trimmed => &trimmed.quad,
            _ => &mesh.0,
        }
        .clone();
        let Some(cells) = cells else {
            if trimmed.is_some() {
                mesh.set_if_neq(Mesh2d(quad));
                commands.entity(entity).remove::<TrimmedSprite>();
            }
            continue;
        };
        loading.remove(&entity);
        let known = made
            .get(&cells)
            .and_then(|id| meshes.get_strong_handle(*id));
        let handle = known.unwrap_or_else(|| {
            made.retain(|_, id| meshes.contains(*id));
            // Not compressed, unlike Bevy's quad: Bevy 0.20.1 draws a compressed mesh in the wrong
            // place when it takes the place of another one on the same sprite.
            let handle = meshes.add(cells.mesh());
            made.insert(cells, handle.id());
            handle
        });
        if mesh.0 != handle {
            mesh.0 = handle.clone();
            commands.entity(entity).insert(TrimmedSprite {
                quad,
                trimmed: handle,
            });
        }
    }
    if !loading.is_empty() {
        loading.retain(|entity| {
            sprites.get(*entity).is_ok_and(|(_, sprite, ..)| {
                visible_cells_of(&sprite.image).is_some_and(|slot| slot.get().is_none())
            })
        });
    }
}
