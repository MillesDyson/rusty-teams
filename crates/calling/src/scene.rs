//! The camera scene: where the person sits over the background, and a picture (texts) laid
//! over the whole frame. Both are local to this client; others only receive the composed video.

use std::sync::Arc;

use image::{RgbaImage, imageops};
use libwebrtc::video_frame::{I420Buffer, VideoBuffer as _};

use crate::mask::Mask;

/// Thousandths of the frame: the scene stays the same at every capture size.
pub const SCENE_UNIT: i32 = 1000;
pub const SCALE_MIN: i32 = 200;
pub const SCALE_MAX: i32 = 1500;

/// The person's picture: its centre in thousandths of the frame and its size in thousandths of
/// the frame size. The default is the camera as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PersonPlacement {
    pub x: i32,
    pub y: i32,
    pub scale: i32,
}

impl Default for PersonPlacement {
    fn default() -> Self {
        PersonPlacement {
            x: SCENE_UNIT / 2,
            y: SCENE_UNIT / 2,
            scale: SCENE_UNIT,
        }
    }
}

impl PersonPlacement {
    pub fn is_identity(&self) -> bool {
        *self == PersonPlacement::default()
    }

    /// Keeps the centre on the frame and the size in range.
    pub fn clamped(self) -> PersonPlacement {
        PersonPlacement {
            x: self.x.clamp(0, SCENE_UNIT),
            y: self.y.clamp(0, SCENE_UNIT),
            scale: self.scale.clamp(SCALE_MIN, SCALE_MAX),
        }
    }

    pub fn to_meta(&self) -> String {
        format!("x={},y={},scale={}", self.x, self.y, self.scale)
    }

    pub fn from_meta(value: &str) -> PersonPlacement {
        let mut placement = PersonPlacement::default();
        for (key, setting) in value.split(',').filter_map(|part| part.split_once('=')) {
            let Ok(number) = setting.trim().parse::<i32>() else {
                continue;
            };
            match key.trim() {
                "x" => placement.x = number,
                "y" => placement.y = number,
                "scale" => placement.scale = number,
                _ => {}
            }
        }
        placement.clamped()
    }

    /// Where the person's picture lands in a `width` x `height` frame: left, top, width,
    /// height in pixels, all even so the chroma planes line up.
    fn rect(&self, width: usize, height: usize) -> (i64, i64, usize, usize) {
        let even = |value: f64| ((value / 2.).round() as i64) * 2;
        let scale = f64::from(self.scale) / f64::from(SCENE_UNIT);
        let placed_width = even(width as f64 * scale).max(2) as usize;
        let placed_height = even(height as f64 * scale).max(2) as usize;
        let centre_x = width as f64 * f64::from(self.x) / f64::from(SCENE_UNIT);
        let centre_y = height as f64 * f64::from(self.y) / f64::from(SCENE_UNIT);
        (
            even(centre_x - placed_width as f64 / 2.),
            even(centre_y - placed_height as f64 / 2.),
            placed_width,
            placed_height,
        )
    }
}

/// A picture over the whole frame, premultiplied RGBA. Drawn by the app (texts); any size, it
/// is stretched to the frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SceneOverlay {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl SceneOverlay {
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Option<SceneOverlay> {
        (width > 0 && height > 0 && rgba.len() == (width * height * 4) as usize).then_some(
            SceneOverlay {
                width,
                height,
                rgba,
            },
        )
    }

    pub fn is_blank(&self) -> bool {
        self.rgba
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| pixel[3] == 0)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CameraScene {
    pub person: PersonPlacement,
    pub overlay: Option<Arc<SceneOverlay>>,
}

impl CameraScene {
    pub fn has_overlay(&self) -> bool {
        self.overlay.is_some()
    }
}

/// Moves and scales the person's picture and its mask together. Outside the moved picture the
/// mask is 0, so the background shows there; the frame keeps the camera picture there, so a
/// blurred background stays the blurred room rather than black.
pub fn place_person(
    buffer: &I420Buffer,
    mask: &Mask,
    placement: PersonPlacement,
) -> (I420Buffer, Mask) {
    let (width, height) = (buffer.width() as usize, buffer.height() as usize);
    let (left, top, placed_width, placed_height) = placement.rect(width, height);
    let mut source = copy(buffer);
    let scaled = source.scale(placed_width as i32, placed_height as i32);
    let mut placed = copy(buffer);
    paste(&scaled, &mut placed, left, top);
    let moved = Mask {
        values: (0..mask.width * mask.height)
            .map(|index| {
                let pixel_x =
                    ((index % mask.width) as f64 + 0.5) / mask.width as f64 * width as f64;
                let pixel_y =
                    ((index / mask.width) as f64 + 0.5) / mask.height as f64 * height as f64;
                let u = (pixel_x - left as f64) / placed_width as f64;
                let v = (pixel_y - top as f64) / placed_height as f64;
                if (0.0..1.0).contains(&u) && (0.0..1.0).contains(&v) {
                    sample(mask, u, v)
                } else {
                    0.
                }
            })
            .collect(),
        ..mask.clone()
    };
    (placed, moved)
}

fn copy(buffer: &I420Buffer) -> I420Buffer {
    let mut copied = I420Buffer::new(buffer.width(), buffer.height());
    paste(buffer, &mut copied, 0, 0);
    copied
}

/// Copies `source` into `target` with its top left corner at (`left`, `top`), clipped to `target`.
fn paste(source: &I420Buffer, target: &mut I420Buffer, left: i64, top: i64) {
    let source_size = [
        (source.width() as i64, source.height() as i64),
        (source.chroma_width() as i64, source.chroma_height() as i64),
        (source.chroma_width() as i64, source.chroma_height() as i64),
    ];
    let target_size = [
        (target.width() as i64, target.height() as i64),
        (target.chroma_width() as i64, target.chroma_height() as i64),
        (target.chroma_width() as i64, target.chroma_height() as i64),
    ];
    let source_strides = source.strides();
    let source_strides = [source_strides.0, source_strides.1, source_strides.2];
    let target_strides = target.strides();
    let target_strides = [target_strides.0, target_strides.1, target_strides.2];
    let (source_y, source_u, source_v) = source.data();
    let source_planes = [source_y, source_u, source_v];
    let (target_y, target_u, target_v) = target.data_mut();
    let target_planes = [target_y, target_u, target_v];
    for (plane, target_plane) in target_planes.into_iter().enumerate() {
        let divisor = if plane == 0 { 1 } else { 2 };
        let (plane_left, plane_top) = (left.div_euclid(divisor), top.div_euclid(divisor));
        let (source_width, source_height) = source_size[plane];
        let (target_width, target_height) = target_size[plane];
        let first_column = plane_left.max(0);
        let last_column = (plane_left + source_width).min(target_width);
        if first_column >= last_column {
            continue;
        }
        let run = (last_column - first_column) as usize;
        for row in plane_top.max(0)..(plane_top + source_height).min(target_height) {
            let source_row = (row - plane_top) as usize;
            let source_start =
                source_row * source_strides[plane] as usize + (first_column - plane_left) as usize;
            let target_start =
                row as usize * target_strides[plane] as usize + first_column as usize;
            target_plane[target_start..target_start + run]
                .copy_from_slice(&source_planes[plane][source_start..source_start + run]);
        }
    }
}

/// Bilinear sample of the mask at `u`, `v` in 0..1.
fn sample(mask: &Mask, u: f64, v: f64) -> f32 {
    let x = (u * mask.width as f64 - 0.5).clamp(0., (mask.width - 1) as f64);
    let y = (v * mask.height as f64 - 0.5).clamp(0., (mask.height - 1) as f64);
    let (left, top) = (x.floor() as usize, y.floor() as usize);
    let (right, bottom) = (
        (left + 1).min(mask.width - 1),
        (top + 1).min(mask.height - 1),
    );
    let (across, down) = ((x - left as f64) as f32, (y - top as f64) as f32);
    let at = |column: usize, row: usize| mask.values[row * mask.width + column];
    let upper = at(left, top) + (at(right, top) - at(left, top)) * across;
    let lower = at(left, bottom) + (at(right, bottom) - at(left, bottom)) * across;
    upper + (lower - upper) * down
}

/// The overlay converted to the frame's planes, kept while overlay and frame size stay.
#[derive(Default)]
pub struct OverlayStage {
    cached: Option<OverlayPlanes>,
}

struct OverlayPlanes {
    source: Arc<SceneOverlay>,
    width: usize,
    height: usize,
    /// Y, U, V colour and the alpha per plane (luma size, chroma size), 0..=255.
    color: [Vec<u8>; 3],
    alpha: [Vec<u8>; 2],
}

impl OverlayStage {
    pub fn blend(&mut self, buffer: &mut I420Buffer, overlay: &Arc<SceneOverlay>) {
        let (width, height) = (buffer.width() as usize, buffer.height() as usize);
        let fresh = self.cached.as_ref().is_some_and(|cached| {
            Arc::ptr_eq(&cached.source, overlay) && (cached.width, cached.height) == (width, height)
        });
        if !fresh {
            self.cached = OverlayPlanes::new(overlay, width, height);
        }
        if let Some(planes) = &self.cached {
            planes.blend(buffer);
        }
    }
}

impl OverlayPlanes {
    fn new(overlay: &Arc<SceneOverlay>, width: usize, height: usize) -> Option<OverlayPlanes> {
        let image = RgbaImage::from_raw(overlay.width, overlay.height, overlay.rgba.clone())?;
        let image = if (image.width() as usize, image.height() as usize) == (width, height) {
            image
        } else {
            imageops::resize(
                &image,
                width as u32,
                height as u32,
                imageops::FilterType::Triangle,
            )
        };
        let (chroma_width, chroma_height) = (width.div_ceil(2), height.div_ceil(2));
        let mut luma = vec![0u8; width * height];
        let mut luma_alpha = vec![0u8; width * height];
        let mut chroma = [
            vec![0u8; chroma_width * chroma_height],
            vec![0u8; chroma_width * chroma_height],
        ];
        let mut chroma_alpha = vec![0u8; chroma_width * chroma_height];
        let pixel = |x: usize, y: usize| {
            let rgba = image
                .get_pixel(x.min(width - 1) as u32, y.min(height - 1) as u32)
                .0;
            straight(rgba)
        };
        for y in 0..height {
            for x in 0..width {
                let (red, green, blue, alpha) = pixel(x, y);
                luma[y * width + x] = luma_of(red, green, blue);
                luma_alpha[y * width + x] = alpha;
            }
        }
        for row in 0..chroma_height {
            for column in 0..chroma_width {
                let (mut weight, mut red, mut green, mut blue) = (0u32, 0u32, 0u32, 0u32);
                for (x, y) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let (r, g, b, a) = pixel(column * 2 + x, row * 2 + y);
                    let a = u32::from(a);
                    weight += a;
                    red += u32::from(r) * a;
                    green += u32::from(g) * a;
                    blue += u32::from(b) * a;
                }
                let index = row * chroma_width + column;
                chroma_alpha[index] = (weight / 4) as u8;
                if let (Some(red), Some(green), Some(blue)) = (
                    red.checked_div(weight),
                    green.checked_div(weight),
                    blue.checked_div(weight),
                ) {
                    let (u, v) = chroma_of(red as u8, green as u8, blue as u8);
                    chroma[0][index] = u;
                    chroma[1][index] = v;
                }
            }
        }
        let [u, v] = chroma;
        Some(OverlayPlanes {
            source: overlay.clone(),
            width,
            height,
            color: [luma, u, v],
            alpha: [luma_alpha, chroma_alpha],
        })
    }

    fn blend(&self, buffer: &mut I420Buffer) {
        let (chroma_width, chroma_height) = (self.width.div_ceil(2), self.height.div_ceil(2));
        let (stride_y, stride_u, stride_v) = buffer.strides();
        let (plane_y, plane_u, plane_v) = buffer.data_mut();
        let planes = [
            (plane_y, stride_y as usize, self.width, self.height, 0),
            (plane_u, stride_u as usize, chroma_width, chroma_height, 1),
            (plane_v, stride_v as usize, chroma_width, chroma_height, 1),
        ];
        for (index, (plane, stride, plane_width, plane_height, alpha)) in
            planes.into_iter().enumerate()
        {
            let (color, alpha) = (&self.color[index], &self.alpha[alpha]);
            for row in 0..plane_height {
                for column in 0..plane_width {
                    let at = row * plane_width + column;
                    let weight = u32::from(alpha[at]);
                    if weight == 0 {
                        continue;
                    }
                    let target = &mut plane[row * stride + column];
                    *target = ((u32::from(*target) * (255 - weight)
                        + u32::from(color[at]) * weight
                        + 127)
                        / 255) as u8;
                }
            }
        }
    }
}

fn straight(rgba: [u8; 4]) -> (u8, u8, u8, u8) {
    let alpha = rgba[3];
    if alpha == 0 {
        return (0, 0, 0, 0);
    }
    let undo = |channel: u8| {
        ((u32::from(channel) * 255 + u32::from(alpha) / 2) / u32::from(alpha)).min(255) as u8
    };
    (undo(rgba[0]), undo(rgba[1]), undo(rgba[2]), alpha)
}

/// BT.601 limited range, as libyuv's RGB to I420.
fn luma_of(red: u8, green: u8, blue: u8) -> u8 {
    let (red, green, blue) = (i32::from(red), i32::from(green), i32::from(blue));
    (((66 * red + 129 * green + 25 * blue + 128) >> 8) + 16).clamp(0, 255) as u8
}

fn chroma_of(red: u8, green: u8, blue: u8) -> (u8, u8) {
    let (red, green, blue) = (i32::from(red), i32::from(green), i32::from(blue));
    let u = ((-38 * red - 74 * green + 112 * blue + 128) >> 8) + 128;
    let v = ((112 * red - 94 * green - 18 * blue + 128) >> 8) + 128;
    (u.clamp(0, 255) as u8, v.clamp(0, 255) as u8)
}

#[cfg(test)]
mod tests {
    const NEUTRAL_CHROMA: u8 = 128;
    use super::*;

    fn frame(width: u32, height: u32, luma: impl Fn(usize, usize) -> u8) -> I420Buffer {
        let mut buffer = I420Buffer::new(width, height);
        let stride = buffer.strides().0 as usize;
        let (y, u, v) = buffer.data_mut();
        for row in 0..height as usize {
            for column in 0..width as usize {
                y[row * stride + column] = luma(column, row);
            }
        }
        u.fill(NEUTRAL_CHROMA);
        v.fill(NEUTRAL_CHROMA);
        buffer
    }

    fn luma_at(buffer: &I420Buffer, x: usize, y: usize) -> u8 {
        buffer.data().0[y * buffer.strides().0 as usize + x]
    }

    #[test]
    fn the_default_placement_leaves_the_camera_as_it_is() {
        assert!(PersonPlacement::default().is_identity());
        assert_eq!(PersonPlacement::default().rect(640, 360), (0, 0, 640, 360));
    }

    #[test]
    fn placement_survives_the_meta_text_and_is_clamped() {
        let placement = PersonPlacement {
            x: 250,
            y: 700,
            scale: 600,
        };
        assert_eq!(PersonPlacement::from_meta(&placement.to_meta()), placement);
        let wild = PersonPlacement::from_meta("x=-50,y=4000,scale=9");
        assert_eq!(
            wild,
            PersonPlacement {
                x: 0,
                y: 1000,
                scale: SCALE_MIN
            }
        );
        assert_eq!(
            PersonPlacement::from_meta("nonsense"),
            PersonPlacement::default()
        );
    }

    #[test]
    fn a_smaller_person_moves_with_its_mask_and_leaves_background_around() {
        let buffer = frame(64, 32, |column, _| if column < 40 { 200 } else { 90 });
        let mask = Mask::filled(16, 8, 1.);
        let placement = PersonPlacement {
            x: 250,
            y: 500,
            scale: 500,
        };
        let (placed, moved) = place_person(&buffer, &mask, placement);
        assert_eq!((placed.width(), placed.height()), (64, 32));
        assert_eq!(luma_at(&placed, 8, 16), 200);
        assert_eq!(luma_at(&placed, 24, 16), 90);
        // Where the person was, the camera picture stays for the background stage.
        assert_eq!(luma_at(&placed, 48, 16), 90);
        assert_eq!(luma_at(&placed, 36, 16), 200);
        let at = |column: usize, row: usize| moved.values[row * moved.width + column];
        assert_eq!(at(4, 4), 1.);
        assert_eq!(at(12, 4), 0.);
        assert_eq!(at(4, 0), 0.);
    }

    #[test]
    fn a_person_pushed_past_the_edge_is_clipped_not_wrapped() {
        let buffer = frame(64, 32, |column, _| if column < 32 { 50 } else { 220 });
        let mask = Mask::filled(16, 8, 1.);
        let placement = PersonPlacement {
            x: 1000,
            y: 500,
            scale: 1000,
        };
        let (placed, moved) = place_person(&buffer, &mask, placement);
        assert_eq!(luma_at(&placed, 40, 10), 50);
        assert_eq!(luma_at(&placed, 10, 10), 50);
        assert_eq!(moved.values[4 * 16 + 2], 0.);
        assert_eq!(moved.values[4 * 16 + 12], 1.);
    }

    fn overlay(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> Arc<SceneOverlay> {
        let rgba = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .flat_map(|(x, y)| pixel(x, y))
            .collect();
        Arc::new(SceneOverlay::new(width, height, rgba).unwrap())
    }

    #[test]
    fn an_opaque_white_overlay_pixel_replaces_the_frame_and_a_clear_one_keeps_it() {
        let mut buffer = frame(8, 8, |_, _| 60);
        let white_left = overlay(8, 8, |x, _| {
            if x < 4 {
                [255, 255, 255, 255]
            } else {
                [0, 0, 0, 0]
            }
        });
        OverlayStage::default().blend(&mut buffer, &white_left);
        assert_eq!(luma_at(&buffer, 1, 1), 235);
        assert_eq!(luma_at(&buffer, 6, 6), 60);
    }

    #[test]
    fn a_half_clear_overlay_mixes_with_the_frame() {
        let mut buffer = frame(4, 4, |_, _| 16);
        let half_white = overlay(4, 4, |_, _| [128, 128, 128, 128]);
        OverlayStage::default().blend(&mut buffer, &half_white);
        let luma = luma_at(&buffer, 0, 0);
        assert!((120..=130).contains(&luma), "half white over black: {luma}");
    }

    #[test]
    fn an_overlay_of_another_size_is_stretched_to_the_frame() {
        let mut buffer = frame(16, 8, |_, _| 60);
        let red_top = overlay(4, 4, |_, y| {
            if y < 2 {
                [255, 0, 0, 255]
            } else {
                [0, 0, 0, 0]
            }
        });
        OverlayStage::default().blend(&mut buffer, &red_top);
        assert_eq!(luma_at(&buffer, 8, 0), luma_of(255, 0, 0));
        assert_eq!(luma_at(&buffer, 8, 7), 60);
        let v = buffer.data().2[0];
        assert!(v > 200, "red shows in V: {v}");
    }

    #[test]
    fn an_overlay_needs_its_whole_picture() {
        assert!(SceneOverlay::new(2, 2, vec![0; 15]).is_none());
        assert!(SceneOverlay::new(0, 2, Vec::new()).is_none());
        assert!(SceneOverlay::new(1, 1, vec![0; 4]).unwrap().is_blank());
    }
}
