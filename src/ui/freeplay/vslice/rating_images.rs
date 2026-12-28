//! Images a script shows in place of a chart's rating (`set_freeplay_image`): one over each
//! digit of its capsule, and one where the stars go.

use super::*;

/// The capsule digits' own scale.
const DIGIT_SCALE: f32 = 0.9;

/// What the image replaces.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum RatingImageSpot {
    /// Digit `place` of the capsule at `slot`, whose untrimmed frame measures `canvas`.
    Digit {
        slot: usize,
        place: usize,
        canvas: [f32; 2],
    },
    /// The stars, flames and exact rating of the selected song.
    Stars,
}

/// A sprite that stays hidden until a script gives its spot an image.
#[derive(Component)]
pub(crate) struct VSliceRatingImage {
    spot: RatingImageSpot,
    /// Path of the image loaded last and its frame; `None` inside when it could not be loaded.
    loaded: Option<(String, Option<LoadedImage>)>,
}

struct LoadedImage {
    geom: FrameGeom,
    canvas: [f32; 2],
}

impl VSliceRatingImage {
    pub(crate) fn new(spot: RatingImageSpot) -> Self {
        Self { spot, loaded: None }
    }
}

/// Flixel position, inside the capsule, of an image of `image` pixels in place of digit `place`:
/// centred on the digit (`CapsuleNumber.set_digit` calls `centerOffsets`).
pub(crate) fn digit_image_pos(place: usize, digit: [f32; 2], image: [f32; 2]) -> [f32; 2] {
    let [x, y] = rating_digit_pos(place);
    [
        x + (digit[0] - image[0]) * 0.5,
        y + (digit[1] - image[1]) * 0.5,
    ]
}

/// `<path>`, cut to its first frame when a Sparrow `.xml` is next to it.
fn load_sheet(
    mods: &ModRegistry,
    asset_server: &AssetServer,
    layouts: &mut Assets<TextureAtlasLayout>,
    path: &str,
) -> Option<SparrowSheet> {
    let sheet = SparrowSheet::load(mods, asset_server, layouts, path)
        .or_else(|| SparrowSheet::load_static(mods, asset_server, layouts, path));
    if sheet.is_none() {
        warn!("[Freeplay] rating image '{path}' is missing or is not a PNG");
    }
    sheet
}

/// Shows, places and hides the script images of the ratings.
#[allow(clippy::too_many_arguments)] // The Freeplay state plus what loading an image needs.
pub(crate) fn sync_vslice_rating_images(
    view: Res<VSliceFreeplayView>,
    model: Res<FreeplayModel>,
    menu: Res<MainMenuState>,
    look: Option<Res<MenuScriptLook>>,
    mods: Option<Res<ModRegistry>>,
    asset_server: Res<AssetServer>,
    mut layouts: ResMut<Assets<TextureAtlasLayout>>,
    mut images: Query<(
        &mut VSliceRatingImage,
        &mut Sprite,
        &mut Transform,
        &mut Visibility,
    )>,
) {
    let (true, Some(look), Some(mods)) = (view.open, look, mods) else {
        return;
    };
    let diff = menu.freeplay_diff();
    for (mut image, mut sprite, mut tf, mut vis) in &mut images {
        let want: Option<&FreeplayScriptImage> = match image.spot {
            RatingImageSpot::Digit { slot, .. } => view
                .slot_songs
                .get(&slot)
                .and_then(|id| menu.songs.iter().find(|song| song.id == *id))
                .and_then(|song| rating_image(Some(&look), &model, song, diff)),
            RatingImageSpot::Stars => menu
                .songs
                .get(menu.song_idx)
                .filter(|_| !model.random_selected)
                .and_then(|song| stars_image(Some(&look), &model, song, diff)),
        };
        let Some(want) = want else {
            vis.set_if_neq(Visibility::Hidden);
            continue;
        };
        if image
            .loaded
            .as_ref()
            .is_none_or(|(path, _)| *path != want.path)
        {
            let sheet = load_sheet(&mods, &asset_server, &mut layouts, &want.path);
            if let Some(sheet) = &sheet {
                *sprite = sheet.sprite();
            }
            let loaded = sheet.map(|sheet| LoadedImage {
                geom: FrameGeom::of(&sheet),
                canvas: sheet.canvas,
            });
            image.loaded = Some((want.path.clone(), loaded));
        }
        let Some((_, Some(loaded))) = &image.loaded else {
            vis.set_if_neq(Visibility::Hidden);
            continue;
        };
        let (translation, scale) = match image.spot {
            RatingImageSpot::Digit { place, canvas, .. } => {
                let [x, y] = digit_image_pos(place, canvas, loaded.canvas);
                let center = loaded.geom.center(
                    0,
                    [x + want.offset[0], y + want.offset[1]],
                    [0.0, 0.0],
                    [DIGIT_SCALE, DIGIT_SCALE],
                    1.2,
                );
                (center, DIGIT_SCALE)
            }
            RatingImageSpot::Stars => {
                let [x, y] = [STARS_POS[0] + want.offset[0], STARS_POS[1] + want.offset[1]];
                let center = loaded
                    .geom
                    .center(0, [0.0, 0.0], [0.0, 0.0], [1.0, 1.0], 0.0);
                (flx(x, y, Z_HUD) + center, 1.0)
            }
        };
        tf.translation = translation;
        tf.scale = Vec3::new(scale, scale, 1.0);
        vis.set_if_neq(Visibility::Inherited);
    }
}
