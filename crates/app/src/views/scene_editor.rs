//! The camera scene editor: the self view doubles as a canvas where the person and the texts
//! are dragged into place and resized from their corner. It sits in a call side panel, opened
//! from the camera menu, and in Settings > Devices.

use std::sync::Arc;
use std::time::Instant;

use app_base::camera_scene::{
    ASPECT_MAX, ASPECT_MIN, Placement, SceneSetup, SceneText, TEXT_SIZE_MAX, TEXT_SIZE_MIN,
    TEXTS_MAX, text_bounds,
};
use calling::VideoKey;
use calling::scene::{SCALE_MAX, SCALE_MIN, SCENE_UNIT};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::call_extras::{CameraMenu, background_items};
use super::widgets::{Corner, corner_badge};
use crate::app_state::AppState;
use crate::call::BackgroundPick;
use crate::i18n::tr;
use crate::theme;

const CANVAS_RADIUS: f32 = 10.;
const HANDLE_SIZE: f32 = 12.;
const SWATCH_SIZE: f32 = 22.;
const SWATCHES: [u32; 6] = [
    0xFF_FF_FF, 0x00_00_00, 0xFF_D2_3F, 0xE5_39_35, 0x1E_88_E5, 0x43_A0_47,
];
pub const SCENE_CANVAS_TAG: &str = "scene-canvas";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Person,
    Text(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Move,
    Resize,
}

#[derive(Debug, Clone, Copy)]
struct Drag {
    target: Target,
    mode: Mode,
    from: Point<Pixels>,
    /// x, y and size (scale or text size) when the drag started.
    origin: (i32, i32, i32),
}

/// A box in thousandths of the frame: left, top, right, bottom.
pub type SceneBox = (i32, i32, i32, i32);

type MeasuredTexts = (Vec<SceneText>, (u32, u32));

/// Where the canvas picture comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SceneFrames {
    /// The running call's self view, which is what the others get.
    Call,
    /// Frames the host hands over with [`SceneEditor::set_frame`] (the Settings preview).
    Given,
}

pub struct SceneEditor {
    app: Entity<AppState>,
    frames: SceneFrames,
    frame: Option<Arc<RenderImage>>,
    canvas_width: f32,
    /// The call panel offers the background menu; Settings has its own beside the preview.
    background_menu: bool,
    selected: Option<Target>,
    drag: Option<Drag>,
    input: Option<(usize, Entity<InputState>, Subscription)>,
    /// Text boxes and the texts and overlay size they were measured for.
    bounds: (MeasuredTexts, Vec<SceneBox>),
    _app_subscription: Subscription,
}

pub fn person_box(person: Placement) -> SceneBox {
    let half = person.scale / 2;
    (
        person.x - half,
        person.y - half,
        person.x + half,
        person.y + half,
    )
}

/// The box as drawn: the self view may be mirrored, the scene never is.
pub fn shown_box(scene_box: SceneBox, mirrored: bool) -> SceneBox {
    let (left, top, right, bottom) = scene_box;
    if mirrored {
        (SCENE_UNIT - right, top, SCENE_UNIT - left, bottom)
    } else {
        scene_box
    }
}

/// The part of a box inside the frame; an empty box keeps its centre.
pub fn clipped_box(scene_box: SceneBox) -> SceneBox {
    let (left, top, right, bottom) = scene_box;
    let clip = |value: i32| value.clamp(0, SCENE_UNIT);
    (clip(left), clip(top), clip(right), clip(bottom))
}

/// A frame's width per 1000 of height, as the scene stores it.
fn frame_aspect(image: &RenderImage) -> Option<i32> {
    let size = image.size(0);
    let (width, height) = (size.width.0, size.height.0);
    (width > 0 && height > 0).then(|| {
        (width as i64 * 1000 / height as i64).clamp(ASPECT_MIN as i64, ASPECT_MAX as i64) as i32
    })
}

/// The setup after dragging `target` by `moved` canvas pixels from `origin`, on a canvas of
/// `canvas` pixels.
pub fn dragged(
    setup: &SceneSetup,
    target: Target,
    resize: bool,
    origin: (i32, i32, i32),
    moved: (f32, f32),
    canvas: (f32, f32),
    mirrored: bool,
) -> SceneSetup {
    let (dx, dy) = moved;
    let (width, height) = canvas;
    let unit = SCENE_UNIT as f32;
    let across = (dx / width * unit).round() as i32;
    let across = if mirrored { -across } else { across };
    let down = (dy / height * unit).round() as i32;
    let (x, y, size) = origin;
    let mut setup = setup.clone();
    match target {
        Target::Person if resize => {
            // The box grows around its centre: the corner moves half the size change.
            let grow = ((dx / width + dy / height) * unit).round() as i32;
            setup.person.scale = (size + grow).clamp(SCALE_MIN, SCALE_MAX);
        }
        Target::Person => {
            setup.person.x = (x + across).clamp(0, SCENE_UNIT);
            setup.person.y = (y + down).clamp(0, SCENE_UNIT);
        }
        Target::Text(index) => {
            if let Some(text) = setup.texts.get_mut(index) {
                if resize {
                    text.size = (size + down * 2).clamp(TEXT_SIZE_MIN, TEXT_SIZE_MAX);
                } else {
                    text.x = (x + across).clamp(0, SCENE_UNIT);
                    text.y = (y + down).clamp(0, SCENE_UNIT);
                }
            }
        }
    }
    setup
}

fn origin_of(setup: &SceneSetup, target: Target) -> Option<(i32, i32, i32)> {
    match target {
        Target::Person => Some((setup.person.x, setup.person.y, setup.person.scale)),
        Target::Text(index) => setup
            .texts
            .get(index)
            .map(|text| (text.x, text.y, text.size)),
    }
}

/// Whether the self view shows the frame mirrored right now.
pub fn self_view_mirrored(state: &AppState) -> bool {
    state.call_effects.mirror && state.call_camera_scene.overlay.is_none()
}

/// Moving the person needs a background to show where it was.
pub fn person_movable(state: &AppState) -> bool {
    state.call_background != BackgroundPick::None
}

impl SceneEditor {
    pub fn new(
        app: Entity<AppState>,
        frames: SceneFrames,
        canvas_width: f32,
        background_menu: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let app_subscription = cx.observe(&app, |_, _, cx| cx.notify());
        // Words typed and not yet stored are kept when the panel closes.
        cx.on_release(|editor, cx| {
            if editor.input.is_some() {
                editor.app.update(cx, |state, cx| {
                    let setup = state.call_scene.clone();
                    state.set_call_scene(setup, cx);
                });
            }
        })
        .detach();
        SceneEditor {
            app,
            frames,
            frame: None,
            canvas_width,
            background_menu,
            selected: None,
            drag: None,
            input: None,
            bounds: ((Vec::new(), (0, 0)), Vec::new()),
            _app_subscription: app_subscription,
        }
    }

    pub fn set_frame(&mut self, frame: Option<Arc<RenderImage>>) {
        self.frame = frame;
    }

    /// The canvas has the camera frame's shape, so boxes land where the texts are drawn.
    fn canvas_for(&self, aspect: i32) -> (f32, f32) {
        (
            self.canvas_width,
            self.canvas_width * 1000. / aspect.max(1) as f32,
        )
    }

    fn setup(&self, cx: &App) -> SceneSetup {
        self.app.read(cx).call_scene.clone()
    }

    fn text_boxes(&mut self, setup: &SceneSetup) -> Vec<SceneBox> {
        let key = (setup.texts.clone(), setup.overlay_size());
        if self.bounds.0 != key {
            self.bounds = (key, text_bounds(&setup.texts, setup.overlay_size()));
        }
        self.bounds.1.clone()
    }

    fn begin_drag(
        &mut self,
        target: Target,
        mode: Mode,
        from: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(origin) = origin_of(&self.setup(cx), target) else {
            return;
        };
        self.select(Some(target), window, cx);
        self.drag = Some(Drag {
            target,
            mode,
            from,
            origin,
        });
        cx.notify();
    }

    fn drag_to(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = self.drag else {
            return;
        };
        let state = self.app.read(cx);
        let moved = (
            f32::from(position.x - drag.from.x),
            f32::from(position.y - drag.from.y),
        );
        let setup = dragged(
            &state.call_scene,
            drag.target,
            drag.mode == Mode::Resize,
            drag.origin,
            moved,
            self.canvas_for(state.call_scene.aspect),
            self_view_mirrored(state),
        );
        self.app
            .update(cx, |state, cx| state.preview_call_scene(setup, cx));
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        if self.drag.take().is_none() {
            return;
        }
        let setup = self.setup(cx);
        self.store(setup, cx);
    }

    fn store(&mut self, setup: SceneSetup, cx: &mut Context<Self>) {
        self.app
            .update(cx, |state, cx| state.set_call_scene(setup, cx));
        cx.notify();
    }

    /// Selecting a text opens a field for its words.
    fn select(&mut self, target: Option<Target>, window: &mut Window, cx: &mut Context<Self>) {
        if self.input.is_some() && self.selected != target {
            let setup = self.setup(cx);
            self.store(setup, cx);
        }
        self.selected = target;
        let Some(Target::Text(index)) = target else {
            self.input = None;
            return;
        };
        if self.input.as_ref().is_some_and(|(open, ..)| *open == index) {
            return;
        }
        let value = self
            .setup(cx)
            .texts
            .get(index)
            .map(|text| text.text.clone())
            .unwrap_or_default();
        let input = cx.new(|cx| {
            let mut input = InputState::new(window, cx)
                .placeholder(tr("settings.devices.scene_text_placeholder"));
            input.set_value(&value, window, cx);
            input
        });
        // Typing shows the words live; they are stored when the field is left.
        let subscription =
            cx.subscribe_in(
                &input,
                window,
                move |editor, input, event, _, cx| match event {
                    InputEvent::Change => {
                        let value = input.read(cx).value().to_string();
                        let mut setup = editor.setup(cx);
                        if let Some(text) = setup.texts.get_mut(index) {
                            text.text = value;
                            editor
                                .app
                                .update(cx, |state, cx| state.preview_call_scene(setup, cx));
                        }
                    }
                    InputEvent::Blur | InputEvent::PressEnter { .. } => {
                        let setup = editor.setup(cx);
                        editor.store(setup, cx);
                    }
                    InputEvent::Focus => {}
                },
            );
        self.input = Some((index, input, subscription));
    }

    fn add_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut setup = self.setup(cx);
        if setup.texts.len() >= TEXTS_MAX {
            return;
        }
        setup
            .texts
            .push(SceneText::new(&tr("settings.devices.scene_new_text")));
        let index = setup.texts.len() - 1;
        self.store(setup, cx);
        self.select(Some(Target::Text(index)), window, cx);
    }

    fn remove_text(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let mut setup = self.setup(cx);
        if index < setup.texts.len() {
            setup.texts.remove(index);
            self.select(None, window, cx);
            self.store(setup, cx);
        }
    }

    fn color_text(&mut self, index: usize, color: u32, cx: &mut Context<Self>) {
        let mut setup = self.setup(cx);
        if let Some(text) = setup.texts.get_mut(index) {
            text.color = color;
            self.store(setup, cx);
        }
    }

    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.select(None, window, cx);
        self.store(SceneSetup::default(), cx);
    }

    fn picture(&self, cx: &App) -> Option<Arc<RenderImage>> {
        match self.frames {
            SceneFrames::Given => self.frame.clone(),
            SceneFrames::Call => self
                .app
                .read(cx)
                .call
                .as_ref()
                .and_then(|call| call.pictures.live(&VideoKey::LocalCamera, Instant::now())),
        }
    }

    fn render_canvas(&mut self, cx: &mut Context<Self>) -> Stateful<Div> {
        let image = self.picture(cx);
        let state = self.app.read(cx);
        let mirrored = self_view_mirrored(state);
        let setup = state.call_scene.clone();
        let movable = person_movable(state);
        if let Some(aspect) = image.as_ref().and_then(|image| frame_aspect(image))
            && aspect != setup.aspect
        {
            let app = self.app.clone();
            cx.defer(move |cx| {
                app.update(cx, |state, cx| state.set_call_scene_aspect(aspect, cx));
            });
        }
        let (width, height) = self.canvas_for(setup.aspect);
        let text_boxes = self.text_boxes(&setup);
        let mut boxes: Vec<(Target, SceneBox)> = Vec::new();
        if movable {
            boxes.push((Target::Person, person_box(setup.person)));
        }
        boxes.extend(
            text_boxes
                .into_iter()
                .enumerate()
                .map(|(index, scene_box)| (Target::Text(index), scene_box)),
        );
        let selected = self.selected;
        let handles: Vec<AnyElement> = boxes
            .into_iter()
            .map(|(target, scene_box)| {
                self.handle(
                    target,
                    shown_box(scene_box, mirrored),
                    (width, height),
                    selected == Some(target),
                    cx,
                )
            })
            .collect();
        div()
            .id(SCENE_CANVAS_TAG)
            .debug_selector(|| SCENE_CANVAS_TAG.into())
            .relative()
            .w(px(width))
            .h(px(height))
            .flex_none()
            .overflow_hidden()
            .rounded(px(CANVAS_RADIUS))
            .bg(theme::background())
            .children(image.map(|image| {
                img(ImageSource::Render(image))
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .object_fit(ObjectFit::Cover)
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|editor, _, window, cx| {
                    editor.select(None, window, cx);
                    cx.notify();
                }),
            )
            .children(handles)
            .when(self.drag.is_some(), |canvas_div| {
                // While dragging, follow the pointer anywhere in the window, not only over the
                // canvas.
                let editor = cx.entity();
                canvas_div.child(
                    canvas(
                        |_, _, _| {},
                        move |_, _, window, _| {
                            let moving = editor.clone();
                            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                                if phase.bubble() && event.pressed_button == Some(MouseButton::Left)
                                {
                                    moving.update(cx, |editor, cx| {
                                        editor.drag_to(event.position, cx)
                                    });
                                }
                            });
                            let ending = editor.clone();
                            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                                if phase.bubble() && event.button == MouseButton::Left {
                                    ending.update(cx, |editor, cx| editor.end_drag(cx));
                                }
                            });
                        },
                    )
                    .absolute()
                    .size_0(),
                )
            })
    }

    /// A box over the canvas: drag it to move, drag its corner to resize.
    fn handle(
        &self,
        target: Target,
        shown: SceneBox,
        canvas: (f32, f32),
        selected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (width, height) = canvas;
        // Drawn clipped to the canvas, so the resize corner of a large box stays reachable.
        let (left, top, right, bottom) = clipped_box(shown);
        let unit = SCENE_UNIT as f32;
        let to_x = |value: i32| width * value as f32 / unit;
        let to_y = |value: i32| height * value as f32 / unit;
        let id = match target {
            Target::Person => "scene-person".to_owned(),
            Target::Text(index) => format!("scene-text-{index}"),
        };
        let outline = if selected {
            theme::accent()
        } else {
            theme::white().opacity(0.8)
        };
        let selector = id.clone();
        div()
            .id(SharedString::from(id))
            .debug_selector(move || selector.clone())
            .absolute()
            .left(px(to_x(left)))
            .top(px(to_y(top)))
            .w(px((to_x(right) - to_x(left)).max(HANDLE_SIZE)))
            .h(px((to_y(bottom) - to_y(top)).max(HANDLE_SIZE)))
            .border_1()
            .border_color(if selected {
                theme::accent()
            } else {
                theme::white().opacity(0.8)
            })
            .bg(outline.opacity(0.12))
            .cursor_move()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |editor, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    editor.begin_drag(target, Mode::Move, event.position, window, cx);
                }),
            )
            .child(
                corner_badge(Corner::BottomRight, HANDLE_SIZE / 2.)
                    .size(px(HANDLE_SIZE))
                    .rounded_full()
                    .bg(outline)
                    .cursor(CursorStyle::ResizeUpLeftDownRight)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |editor, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            editor.begin_drag(target, Mode::Resize, event.position, window, cx);
                        }),
                    ),
            )
            .into_any_element()
    }

    fn render_text_row(&self, setup: &SceneSetup, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Some(Target::Text(index)) = self.selected else {
            return None;
        };
        let (open, input, _) = self.input.as_ref()?;
        let text = setup.texts.get(index).filter(|_| *open == index)?;
        let swatches = SWATCHES.map(|color| {
            let selected = text.color == color;
            div()
                .id(SharedString::from(format!("scene-color-{color:06x}")))
                .size(px(SWATCH_SIZE))
                .flex_none()
                .rounded_full()
                .cursor_pointer()
                .bg(theme::color(color))
                .border_2()
                .border_color(if selected {
                    theme::accent()
                } else {
                    theme::border_strong()
                })
                .on_click(cx.listener(move |editor, _, _, cx| editor.color_text(index, color, cx)))
        });
        Some(
            v_flex()
                .gap(px(8.))
                .child(Input::new(input))
                .child(
                    h_flex()
                        .gap(px(6.))
                        .flex_wrap()
                        .items_center()
                        .children(swatches)
                        .child(div().flex_1())
                        .child(
                            Button::new("scene-remove-text")
                                .ghost()
                                .small()
                                .label(tr("settings.devices.scene_remove_text"))
                                .on_click(cx.listener(move |editor, _, window, cx| {
                                    editor.remove_text(index, window, cx)
                                })),
                        ),
                )
                .into_any_element(),
        )
    }
}

impl Render for SceneEditor {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let canvas = self.render_canvas(cx);
        let state = self.app.read(cx);
        let setup = state.call_scene.clone();
        let hint = if person_movable(state) {
            tr("settings.devices.scene_hint")
        } else {
            tr("settings.devices.scene_needs_background")
        };
        let background = self.background_menu.then(|| {
            let menu = CameraMenu::of(state);
            let app = self.app.clone();
            Button::new("scene-background")
                .outline()
                .small()
                .label(format!(
                    "{}: {}",
                    tr("calls.chrome.background"),
                    menu.label()
                ))
                .dropdown_menu(move |popup, _, _| background_items(popup, &app, &menu))
        });
        let full = setup.texts.len() >= TEXTS_MAX;
        let default = setup.is_default();
        let text_row = self.render_text_row(&setup, cx);
        v_flex()
            .gap(px(10.))
            .child(canvas)
            .children(background)
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(theme::text_muted())
                    .child(hint),
            )
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(
                        Button::new("scene-add-text")
                            .outline()
                            .small()
                            .disabled(full)
                            .label(tr("settings.devices.scene_add_text"))
                            .on_click(
                                cx.listener(|editor, _, window, cx| editor.add_text(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("scene-reset")
                            .ghost()
                            .small()
                            .disabled(default)
                            .label(tr("settings.devices.scene_reset"))
                            .on_click(
                                cx.listener(|editor, _, window, cx| editor.reset(window, cx)),
                            ),
                    ),
            )
            .children(text_row)
    }
}

#[cfg(test)]
mod tests {
    use app_base::camera_scene::{Placement, SceneSetup, SceneText, TEXT_SIZE_MAX};
    use calling::scene::SCALE_MIN;

    use super::{Target, dragged, person_box, shown_box};

    const CANVAS: (f32, f32) = (384., 216.);

    fn with_text() -> SceneSetup {
        SceneSetup {
            texts: vec![SceneText::new("Hi")],
            ..SceneSetup::default()
        }
    }

    #[test]
    fn dragging_the_person_moves_its_centre_by_the_canvas_share() {
        let setup = SceneSetup::default();
        let quarter = (CANVAS.0 / 4., 0.);
        let moved = dragged(
            &setup,
            Target::Person,
            false,
            (500, 500, 1000),
            quarter,
            CANVAS,
            false,
        );
        assert_eq!((moved.person.x, moved.person.y), (750, 500));
        let mirrored = dragged(
            &setup,
            Target::Person,
            false,
            (500, 500, 1000),
            quarter,
            CANVAS,
            true,
        );
        assert_eq!(mirrored.person.x, 250);
    }

    #[test]
    fn resizing_stays_in_range() {
        let setup = SceneSetup::default();
        let shrink = (-CANVAS.0, -CANVAS.1);
        let small = dragged(
            &setup,
            Target::Person,
            true,
            (500, 500, 1000),
            shrink,
            CANVAS,
            false,
        );
        assert_eq!(small.person.scale, SCALE_MIN);
        let grow = (0., CANVAS.1);
        let text = dragged(
            &with_text(),
            Target::Text(0),
            true,
            (500, 833, 80),
            grow,
            CANVAS,
            false,
        );
        assert_eq!(text.texts[0].size, TEXT_SIZE_MAX);
    }

    #[test]
    fn a_text_moves_and_a_missing_one_is_left_alone() {
        let setup = with_text();
        let up = (0., -CANVAS.1 / 2.);
        let moved = dragged(
            &setup,
            Target::Text(0),
            false,
            (500, 833, 80),
            up,
            CANVAS,
            false,
        );
        assert_eq!((moved.texts[0].x, moved.texts[0].y), (500, 333));
        let missing = dragged(
            &setup,
            Target::Text(4),
            false,
            (0, 0, 0),
            (10., 10.),
            CANVAS,
            false,
        );
        assert_eq!(missing, setup);
    }

    #[test]
    fn a_mirrored_view_draws_boxes_on_the_other_side() {
        let scene_box = person_box(Placement {
            x: 250,
            y: 500,
            scale: 400,
        });
        assert_eq!(scene_box, (50, 300, 450, 700));
        assert_eq!(shown_box(scene_box, true), (550, 300, 950, 700));
        assert_eq!(shown_box(scene_box, false), scene_box);
    }
}
