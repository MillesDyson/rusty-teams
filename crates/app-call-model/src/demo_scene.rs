use std::sync::Arc;

use calling::blur::{compose, compose_i420};
use calling::camera::i420_from_rgba;
use calling::composite::{Backdrop, PicturePlanes, composite};
use calling::mask::Mask;
use calling::matte::{Planes, refine};
use calling::scene::{CameraScene, OverlayStage, place_person};
use calling::video_frame::bgra_from_i420;
use calling::{BackgroundPicture, VideoPicture};

pub const SCENE_WIDTH: usize = 640;
pub const SCENE_HEIGHT: usize = 360;
const STRIPE: usize = 18;
const HEAD: (f32, f32, f32, f32) = (0.5, 0.36, 0.11, 0.2);
const SHOULDERS: (f32, f32, f32, f32) = (0.5, 0.92, 0.3, 0.38);
const SKIN: [u8; 3] = [226, 172, 140];
const SHIRT: [u8; 3] = [52, 92, 168];

fn inside(x: f32, y: f32, (center_x, center_y, radius_x, radius_y): (f32, f32, f32, f32)) -> bool {
    let (dx, dy) = ((x - center_x) / radius_x, (y - center_y) / radius_y);
    dx * dx + dy * dy <= 1.
}

fn person_at(x: f32, y: f32) -> Option<[u8; 3]> {
    if inside(x, y, HEAD) {
        Some(SKIN)
    } else if inside(x, y, SHOULDERS) {
        Some(SHIRT)
    } else {
        None
    }
}

fn background_at(column: usize, row: usize, tick: usize) -> [u8; 3] {
    let stripe = ((column + tick) / STRIPE + row / STRIPE).is_multiple_of(2);
    let shade = (row * 60 / SCENE_HEIGHT) as u8;
    if stripe {
        [214 - shade, 120 + shade, 60]
    } else {
        [48, 150 - shade, 168 + shade / 2]
    }
}

fn scene(tick: usize) -> Vec<u8> {
    let mut rgba = vec![255u8; SCENE_WIDTH * SCENE_HEIGHT * 4];
    for row in 0..SCENE_HEIGHT {
        for column in 0..SCENE_WIDTH {
            let (x, y) = (
                (column as f32 + 0.5) / SCENE_WIDTH as f32,
                (row as f32 + 0.5) / SCENE_HEIGHT as f32,
            );
            let color = person_at(x, y).unwrap_or_else(|| background_at(column, row, tick));
            rgba[(row * SCENE_WIDTH + column) * 4..][..3].copy_from_slice(&color);
        }
    }
    rgba
}

fn person_mask() -> Mask {
    Mask::from_fn(
        256,
        144,
        |x, y| if person_at(x, y).is_some() { 1. } else { 0. },
    )
}

/// The demo self view with the camera scene applied as the effects stage does: the person
/// moved over the background (`picture`, else blurred) and the texts on top. Mirrored like the
/// real self view.
pub fn self_view_in_scene(
    tick: usize,
    blur: bool,
    picture: Option<Arc<BackgroundPicture>>,
    camera_scene: &CameraScene,
    mirror: bool,
    overlay: &mut OverlayStage,
) -> VideoPicture {
    let plain = picture.is_none() || !blur;
    if plain && camera_scene.person.is_identity() && camera_scene.overlay.is_none() {
        let mut picture = self_view(tick, blur);
        if mirror {
            picture.flip_horizontally();
        }
        return picture;
    }
    let rgba = scene(tick);
    let mut buffer = i420_from_rgba(&rgba, SCENE_WIDTH as u32, SCENE_HEIGHT as u32);
    if blur {
        let mut mask = person_mask();
        if !camera_scene.person.is_identity() {
            (buffer, mask) = place_person(&buffer, &mask, camera_scene.person);
        }
        match picture {
            Some(picture) => {
                let (width, height) = (SCENE_WIDTH, SCENE_HEIGHT);
                let planes = PicturePlanes::new(&picture.covering(width, height), width, height);
                let matte = refine(&mask, Planes::of(&buffer));
                composite(&mut buffer, &matte, Backdrop::Picture(&planes));
            }
            None => compose_i420(&mut buffer, &mask),
        }
    }
    if let Some(picture) = &camera_scene.overlay {
        overlay.blend(&mut buffer, picture);
    }
    let mut picture = bgra_from_i420(buffer);
    if mirror && camera_scene.overlay.is_none() {
        picture.flip_horizontally();
    }
    picture
}

/// A drawn head-and-shoulders scene; the mask comes from the drawing, not from the model.
pub fn self_view(tick: usize, blur: bool) -> VideoPicture {
    let mut rgba = scene(tick);
    if blur {
        compose(&mut rgba, SCENE_WIDTH, SCENE_HEIGHT, &person_mask());
    }
    let bgra = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|pixel| [pixel[2], pixel[1], pixel[0], pixel[3]])
        .collect();
    VideoPicture {
        width: SCENE_WIDTH as u32,
        height: SCENE_HEIGHT as u32,
        bgra,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roughness(picture: &VideoPicture, x: usize, y: usize) -> i32 {
        let at = |column: usize| i32::from(picture.bgra[(y * SCENE_WIDTH + column) * 4]);
        (0..12)
            .map(|step| (at(x + step + 1) - at(x + step)).abs())
            .sum()
    }

    #[test]
    fn blurring_the_scene_smooths_the_stripes_and_keeps_the_person() {
        let sharp = self_view(0, false);
        let blurred = self_view(0, true);
        assert!(roughness(&blurred, 30, 20) * 3 < roughness(&sharp, 30, 20));
        let mut person_only = scene(0);
        let everyone = Mask::from_fn(256, 144, |_, _| 1.);
        compose(&mut person_only, SCENE_WIDTH, SCENE_HEIGHT, &everyone);
        let center = (SCENE_HEIGHT / 2 * SCENE_WIDTH + SCENE_WIDTH / 2) * 4;
        let person_bgra = [
            person_only[center + 2],
            person_only[center + 1],
            person_only[center],
        ];
        assert_eq!(blurred.bgra[center..center + 3], person_bgra);
    }

    #[test]
    fn a_video_frame_replaces_the_room_and_the_person_stays() {
        let green = BackgroundPicture::from_rgb([20, 200, 40].repeat(16), 4, 4).unwrap();
        let picture = self_view_in_scene(
            0,
            true,
            Some(Arc::new(green)),
            &CameraScene::default(),
            false,
            &mut OverlayStage::default(),
        );
        let at = |x: usize, y: usize| {
            let index = (y * SCENE_WIDTH + x) * 4;
            let pixel = &picture.bgra[index..index + 3];
            (pixel[2], pixel[1], pixel[0])
        };
        let (red, green, blue) = at(20, 20);
        assert!(
            green > 150 && red < 70 && blue < 90,
            "corner shows the video: {red} {green} {blue}"
        );
        let (red, _, blue) = at(SCENE_WIDTH / 2, SCENE_HEIGHT * 9 / 10);
        assert!(blue > red, "the shirt stays");
    }
}
