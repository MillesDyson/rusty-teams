//! The camera scene the user builds in the scene editor: where they sit over the background and
//! the texts laid over the video. Kept in the local store only; Teams has no such setting.

use std::sync::{Arc, OnceLock};

use calling::scene::{CameraScene, PersonPlacement, SCENE_UNIT, SceneOverlay};
use resvg::{tiny_skia, usvg};
use serde::{Deserialize, Serialize};

pub const SCENE_META_KEY: &str = "call_camera_scene";
/// The overlay is drawn at this size and stretched to the capture size.
pub const OVERLAY_WIDTH: u32 = 1280;
pub const OVERLAY_HEIGHT: u32 = 720;
pub const TEXT_SIZE_MIN: i32 = 20;
pub const TEXT_SIZE_MAX: i32 = 300;
pub const TEXT_SIZE_DEFAULT: i32 = 80;
pub const TEXT_COLOR_DEFAULT: u32 = 0xFF_FF_FF;
pub const TEXT_MAX_CHARS: usize = 120;
pub const TEXTS_MAX: usize = 8;
const FONT: &[u8] = include_bytes!("../../app/assets/fonts/GoogleSansFlex-Bold.ttf");
const FONT_FAMILY: &str = "Google Sans Flex";
/// Outline width as a share of the font size, so light text reads on a light background.
const OUTLINE_SHARE: f32 = 0.08;

/// One text over the video. `x`, `y` are its centre and `size` its height, in thousandths of
/// the frame.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SceneText {
    pub text: String,
    pub x: i32,
    pub y: i32,
    pub size: i32,
    pub color: u32,
}

impl SceneText {
    pub fn new(text: &str) -> SceneText {
        SceneText {
            text: text.to_owned(),
            x: SCENE_UNIT / 2,
            y: SCENE_UNIT * 5 / 6,
            size: TEXT_SIZE_DEFAULT,
            color: TEXT_COLOR_DEFAULT,
        }
        .clamped()
    }

    pub fn clamped(self) -> SceneText {
        SceneText {
            text: self.text.chars().take(TEXT_MAX_CHARS).collect(),
            x: self.x.clamp(0, SCENE_UNIT),
            y: self.y.clamp(0, SCENE_UNIT),
            size: self.size.clamp(TEXT_SIZE_MIN, TEXT_SIZE_MAX),
            color: self.color & 0xFF_FF_FF,
        }
    }

    fn shows(&self) -> bool {
        !self.text.trim().is_empty()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SceneSetup {
    pub person: Placement,
    pub texts: Vec<SceneText>,
}

/// `PersonPlacement` as stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Placement {
    pub x: i32,
    pub y: i32,
    pub scale: i32,
}

impl Default for Placement {
    fn default() -> Self {
        Placement::from(PersonPlacement::default())
    }
}

impl From<PersonPlacement> for Placement {
    fn from(placement: PersonPlacement) -> Self {
        Placement {
            x: placement.x,
            y: placement.y,
            scale: placement.scale,
        }
    }
}

impl From<Placement> for PersonPlacement {
    fn from(placement: Placement) -> Self {
        PersonPlacement {
            x: placement.x,
            y: placement.y,
            scale: placement.scale,
        }
        .clamped()
    }
}

impl SceneSetup {
    pub fn from_meta(value: &str) -> SceneSetup {
        serde_json::from_str::<SceneSetup>(value)
            .map(SceneSetup::clamped)
            .unwrap_or_default()
    }

    pub fn to_meta(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    pub fn clamped(self) -> SceneSetup {
        SceneSetup {
            person: Placement::from(PersonPlacement::from(self.person)),
            texts: self
                .texts
                .into_iter()
                .take(TEXTS_MAX)
                .map(SceneText::clamped)
                .collect(),
        }
    }

    pub fn is_default(&self) -> bool {
        *self == SceneSetup::default()
    }

    /// What the camera thread needs: the placement and the texts drawn into one picture.
    pub fn to_camera_scene(&self) -> CameraScene {
        CameraScene {
            person: self.person.into(),
            overlay: render_overlay(&self.texts).map(Arc::new),
        }
    }
}

fn options() -> &'static usvg::Options<'static> {
    static OPTIONS: OnceLock<usvg::Options<'static>> = OnceLock::new();
    OPTIONS.get_or_init(|| {
        let mut fonts = usvg::fontdb::Database::new();
        fonts.load_font_data(FONT.to_vec());
        usvg::Options {
            font_family: FONT_FAMILY.to_owned(),
            fontdb: Arc::new(fonts),
            ..usvg::Options::default()
        }
    })
}

fn escaped(text: &str) -> String {
    text.chars()
        .filter(|letter| !letter.is_control())
        .map(|letter| match letter {
            '&' => "&amp;".to_owned(),
            '<' => "&lt;".to_owned(),
            '>' => "&gt;".to_owned(),
            '"' => "&quot;".to_owned(),
            '\'' => "&apos;".to_owned(),
            other => other.to_string(),
        })
        .collect()
}

/// A dark outline for light colours and a light one for dark colours.
fn outline_for(color: u32) -> &'static str {
    let (red, green, blue) = ((color >> 16) & 0xFF, (color >> 8) & 0xFF, color & 0xFF);
    if red * 299 + green * 587 + blue * 114 > 128_000 {
        "#000000"
    } else {
        "#FFFFFF"
    }
}

fn text_element(text: &SceneText) -> String {
    let unit = SCENE_UNIT as f32;
    let x = OVERLAY_WIDTH as f32 * text.x as f32 / unit;
    let y = OVERLAY_HEIGHT as f32 * text.y as f32 / unit;
    let size = OVERLAY_HEIGHT as f32 * text.size as f32 / unit;
    format!(
        r##"<text x="{x}" y="{y}" text-anchor="middle" dominant-baseline="central" font-family="{FONT_FAMILY}" font-weight="700" font-size="{size}" fill="#{color:06X}" stroke="{outline}" stroke-width="{stroke}" stroke-linejoin="round" paint-order="stroke">{content}</text>"##,
        color = text.color,
        outline = outline_for(text.color),
        stroke = size * OUTLINE_SHARE,
        content = escaped(&text.text),
    )
}

pub fn overlay_svg(texts: &[SceneText]) -> String {
    let elements: String = texts
        .iter()
        .filter(|text| text.shows())
        .map(text_element)
        .collect();
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{OVERLAY_WIDTH}" height="{OVERLAY_HEIGHT}">{elements}</svg>"#
    )
}

/// The texts drawn at `OVERLAY_WIDTH` x `OVERLAY_HEIGHT`, premultiplied RGBA; `None` when no
/// text shows.
pub fn render_overlay(texts: &[SceneText]) -> Option<SceneOverlay> {
    if !texts.iter().any(SceneText::shows) {
        return None;
    }
    let tree = usvg::Tree::from_str(&overlay_svg(texts), options()).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(OVERLAY_WIDTH, OVERLAY_HEIGHT)?;
    resvg::render(
        &tree,
        tiny_skia::Transform::identity(),
        &mut pixmap.as_mut(),
    );
    SceneOverlay::new(OVERLAY_WIDTH, OVERLAY_HEIGHT, pixmap.take())
}

/// Each text's box in thousandths of the frame (left, top, right, bottom), in `texts` order;
/// an empty text has a zero box at its centre. The editor uses it to hit and outline texts.
pub fn text_bounds(texts: &[SceneText]) -> Vec<(i32, i32, i32, i32)> {
    let unit = SCENE_UNIT as f32;
    texts
        .iter()
        .map(|text| {
            let centre = (text.x, text.y, text.x, text.y);
            if !text.shows() {
                return centre;
            }
            let svg = overlay_svg(std::slice::from_ref(text));
            let Ok(tree) = usvg::Tree::from_str(&svg, options()) else {
                return centre;
            };
            let Some(bounds) = tree.root().abs_bounding_box().to_non_zero_rect() else {
                return centre;
            };
            let across = |value: f32| (value / OVERLAY_WIDTH as f32 * unit).round() as i32;
            let down = |value: f32| (value / OVERLAY_HEIGHT as f32 * unit).round() as i32;
            (
                across(bounds.left()),
                down(bounds.top()),
                across(bounds.right()),
                down(bounds.bottom()),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alpha_at(overlay: &SceneOverlay, x: u32, y: u32) -> u8 {
        overlay.rgba[((y * overlay.width + x) * 4 + 3) as usize]
    }

    #[test]
    fn no_text_means_no_overlay_and_the_camera_as_it_is() {
        let setup = SceneSetup::default();
        assert!(setup.is_default());
        let scene = setup.to_camera_scene();
        assert!(scene.person.is_identity());
        assert!(scene.overlay.is_none());
        assert!(render_overlay(&[SceneText::new("   ")]).is_none());
    }

    #[test]
    fn a_text_is_drawn_around_its_centre_and_nowhere_else() {
        let text = SceneText {
            x: 250,
            y: 250,
            ..SceneText::new("Hello")
        };
        let overlay = render_overlay(std::slice::from_ref(&text)).unwrap();
        let painted = |left: u32, top: u32, right: u32, bottom: u32| {
            (top..bottom).any(|y| (left..right).any(|x| alpha_at(&overlay, x, y) > 0))
        };
        assert!(painted(260, 150, 380, 210));
        assert!(!painted(700, 400, 1280, 720));
        let (left, top, right, bottom) = text_bounds(&[text])[0];
        assert!(left < 250 && right > 250 && top < 250 && bottom > 250);
        assert!(right - left < 400);
    }

    #[test]
    fn markup_in_a_text_is_text_not_svg() {
        let overlay = render_overlay(&[SceneText::new("<b>&\"'</b>")]);
        assert!(overlay.is_some());
        assert!(overlay_svg(&[SceneText::new("</text><rect/>")]).contains("&lt;/text&gt;"));
    }

    #[test]
    fn the_setup_survives_the_store_and_wild_values_are_clamped() {
        let setup = SceneSetup {
            person: Placement {
                x: 300,
                y: 600,
                scale: 700,
            },
            texts: vec![SceneText {
                color: 0x12_34_56,
                ..SceneText::new("Live")
            }],
        };
        assert_eq!(SceneSetup::from_meta(&setup.to_meta()), setup);
        let wild = SceneSetup::from_meta(
            r#"{"person":{"x":-9,"y":5000,"scale":1},"texts":[{"text":"x","x":2000,"y":-1,"size":9999,"color":4294967295}]}"#,
        );
        assert_eq!(
            wild.person,
            Placement {
                x: 0,
                y: 1000,
                scale: calling::scene::SCALE_MIN
            }
        );
        assert_eq!(
            (
                wild.texts[0].x,
                wild.texts[0].y,
                wild.texts[0].size,
                wild.texts[0].color
            ),
            (1000, 0, TEXT_SIZE_MAX, 0xFF_FF_FF)
        );
        assert_eq!(SceneSetup::from_meta("not json"), SceneSetup::default());
    }

    #[test]
    fn light_text_gets_a_dark_outline_and_dark_text_a_light_one() {
        assert_eq!(outline_for(0xFF_FF_FF), "#000000");
        assert_eq!(outline_for(0x10_10_10), "#FFFFFF");
    }
}
