//! Drawing on a picture of the message being written (`ImageAnnotationOverlay`): the tools, the
//! marks and what puts them into the picture.

use std::sync::Arc;

use rune::{Phase, TextEdit};
use talia_native_client::send::{LARGEST_PICTURE, Picture};

use super::Main;
use super::notices::Notice;
use super::viewer::Origin;
use crate::draw::{self, Mark, Tool};

/// The colours to draw with after the theme's own (`STROKE_COLORS`), by name.
pub const COLORS: [(&str, [u8; 3]); 5] = [
    ("Red", [0xef, 0x44, 0x44]),
    ("Orange", [0xf5, 0x9e, 0x0b]),
    ("Green", [0x22, 0xc5, 0x5e]),
    ("White", [0xff, 0xff, 0xff]),
    ("Black", [0, 0, 0]),
];

/// A label that is being typed.
pub struct Label {
    /// Where the press was, in the picture's pixels.
    pub at: [f32; 2],
    size: f32,
    pub input: TextEdit,
}

#[derive(Default)]
pub struct Drawing {
    pub tool: Tool,
    /// 0 is the theme's colour, then [`COLORS`].
    pub color: usize,
    pub marks: Vec<Mark>,
    history: Vec<Vec<Mark>>,
    /// The points under the pointer, from the press on.
    pub(super) active: Vec<[f32; 2]>,
    pub label: Option<Label>,
    /// The room for the picture, once it was laid out.
    pub area: Option<[f32; 2]>,
    /// The theme's colour, as the view that was pressed had it.
    theme: [u8; 3],
}

impl Drawing {
    #[must_use]
    pub fn color_of(&self, color: usize, theme: [u8; 3]) -> [u8; 3] {
        color
            .checked_sub(1)
            .and_then(|at| COLORS.get(at))
            .map_or(theme, |(_, color)| *color)
    }

    /// Around a label: light around the theme's colour and around black.
    #[must_use]
    pub fn light_outline(&self) -> bool {
        self.color == 0 || self.color == COLORS.len()
    }

    #[must_use]
    pub fn dirty(&self) -> bool {
        !self.marks.is_empty()
            || !self.active.is_empty()
            || self
                .label
                .as_ref()
                .is_some_and(|label| !label.input.text.trim().is_empty())
    }

    #[must_use]
    pub fn can_undo(&self) -> bool {
        self.label.is_some() || !self.history.is_empty()
    }

    /// The stroke under the pointer as it would be kept, on a picture of this size that is shown
    /// with `scale` points to a pixel.
    #[must_use]
    pub fn active_mark(&self, image: [f32; 2], scale: f32, theme: [u8; 3]) -> Option<Mark> {
        let width = draw::STROKE / scale;
        let color = self.color_of(self.color, theme);
        match (self.tool, self.active.as_slice()) {
            (Tool::Arrow, [from, .., to]) => draw::arrow(*from, *to, width, image, color),
            (Tool::Draw, points) if points.len() >= 2 => Some(Mark::Stroke {
                points: points.to_vec(),
                width,
                color,
            }),
            _ => None,
        }
    }

    fn commit(&mut self, marks: Vec<Mark>) {
        self.history.push(std::mem::replace(&mut self.marks, marks));
    }

    fn add(&mut self, mark: Mark) {
        let mut marks = self.marks.clone();
        marks.push(mark);
        self.commit(marks);
    }

    /// The label that is being typed, put on the picture.
    fn finish_label(&mut self, image: [f32; 2]) {
        let Some(label) = self.label.take() else {
            return;
        };
        let color = self.color_of(self.color, self.theme);
        let made = draw::label(
            &label.input.text,
            label.at,
            label.size,
            image,
            color,
            self.light_outline(),
        );
        if let Some(mark) = made {
            self.add(mark);
        }
    }
}

impl Main {
    /// The drawing in progress.
    #[must_use]
    pub fn drawing(&self) -> Option<&Drawing> {
        self.viewer()?.drawing.as_ref()
    }

    fn drawing_mut(&mut self) -> Option<&mut Drawing> {
        self.viewer_mut()?.drawing.as_mut()
    }

    /// The size of the shown picture, in its own pixels.
    #[must_use]
    pub fn drawn_size(&self) -> Option<[f32; 2]> {
        let full = self.viewer()?.tile().full.as_ref()?;
        Some([full.shown.natural.0, full.shown.natural.1])
    }

    /// Starts to draw on the shown picture, which is one of the message being written.
    pub fn start_drawing(&mut self) {
        if self.drawn_size().is_none() {
            return;
        }
        if let Some(open) = self.viewer_mut()
            && open.draft()
        {
            open.drawing = Some(Drawing::default());
        }
    }

    pub fn cancel_drawing(&mut self) {
        if let Some(open) = self.viewer_mut() {
            open.drawing = None;
        }
    }

    /// Escape: the label being typed first, then the drawing. False when there was neither.
    pub fn escape_drawing(&mut self) -> bool {
        let Some(drawing) = self.drawing_mut() else {
            return false;
        };
        if drawing.label.take().is_none() {
            self.cancel_drawing();
        }
        true
    }

    pub fn drawing_tool(&mut self, tool: Tool) {
        let Some(image) = self.drawn_size() else {
            return;
        };
        if let Some(drawing) = self.drawing_mut() {
            drawing.finish_label(image);
            drawing.tool = tool;
        }
    }

    /// Takes a colour, and leaves the eraser for the pen.
    pub fn drawing_color(&mut self, color: usize) {
        if let Some(drawing) = self.drawing_mut() {
            drawing.color = color;
            if drawing.tool == Tool::Erase {
                drawing.tool = Tool::Draw;
            }
        }
    }

    pub fn drawing_area(&mut self, width: f32, height: f32) {
        if let Some(drawing) = self.drawing_mut() {
            drawing.area = Some([width, height]);
        }
    }

    pub fn undo_drawing(&mut self) {
        if let Some(drawing) = self.drawing_mut()
            && drawing.label.take().is_none()
            && let Some(before) = drawing.history.pop()
        {
            drawing.marks = before;
        }
    }

    /// The pointer on the picture, at `point` in its pixels, where `scale` points of the screen
    /// are one pixel.
    pub fn draw_pointer(&mut self, phase: Phase, point: [f32; 2], scale: f32, theme: [u8; 3]) {
        let Some(image) = self.drawn_size() else {
            return;
        };
        let Some(drawing) = self.drawing_mut() else {
            return;
        };
        drawing.theme = theme;
        let point = [point[0].clamp(0.0, image[0]), point[1].clamp(0.0, image[1])];
        match (phase, drawing.tool) {
            (Phase::Down, Tool::Erase) => {
                let hit = drawing.marks.iter().rposition(|mark| mark.hit(point));
                if let Some(hit) = hit {
                    let mut marks = drawing.marks.clone();
                    marks.remove(hit);
                    drawing.commit(marks);
                }
            }
            (Phase::Down, Tool::Text) => {
                drawing.finish_label(image);
                drawing.label = Some(Label {
                    at: point,
                    size: draw::LABEL / scale,
                    input: TextEdit::default(),
                });
            }
            (Phase::Down, _) => drawing.active = vec![point],
            (Phase::Move, Tool::Draw | Tool::Arrow) if !drawing.active.is_empty() => {
                drawing.active.push(point);
            }
            (Phase::Up, Tool::Draw | Tool::Arrow) if !drawing.active.is_empty() => {
                if drawing.active.last() != Some(&point) {
                    drawing.active.push(point);
                }
                let made = drawing.active_mark(image, scale, theme);
                drawing.active.clear();
                if let Some(mark) = made {
                    drawing.add(mark);
                }
            }
            _ => {}
        }
    }

    /// The words of the label being typed.
    pub fn label_input(&mut self) -> Option<&mut TextEdit> {
        Some(&mut self.drawing_mut()?.label.as_mut()?.input)
    }

    pub fn finish_label(&mut self) {
        let Some(image) = self.drawn_size() else {
            return;
        };
        if let Some(drawing) = self.drawing_mut() {
            drawing.finish_label(image);
        }
    }

    /// Puts the marks into the picture, which takes its place in the message.
    pub fn finish_drawing(&mut self) {
        self.finish_label();
        let Some(open) = self.viewer() else {
            return;
        };
        let Some(drawing) = &open.drawing else {
            return;
        };
        if drawing.marks.is_empty() {
            self.cancel_drawing();
            return;
        }
        let Origin::Draft(old) = &open.entry().origin else {
            return;
        };
        let old = Arc::clone(old);
        let name = open.entry().name.clone();
        let made = (open.tile().file.as_deref())
            .and_then(|file| draw::flatten(file, &drawing.marks))
            .filter(|bytes| bytes.len() <= LARGEST_PICTURE)
            .and_then(|bytes| Picture::new(&drawn_name(&name, &bytes), bytes));
        let Some(picture) = made else {
            self.notify(Notice::error(
                "The drawing could not be saved. Try again or cancel.",
            ));
            return;
        };
        let origin = Origin::Draft(Arc::clone(&picture.bytes));
        let name = picture.name.clone();
        let bytes = Arc::clone(&picture.bytes);
        if self.replace_picture(&old, picture) {
            self.viewed_replaced(origin, name);
            return;
        }
        // Sent or taken out while the drawing waited: what was drawn goes to the same message. If
        // that has no room for it, it says so and the drawing stays.
        let message = self.message_of_viewed();
        if message.is_some_and(|to| self.take_picture(&to, &name, bytes.to_vec(), None)) {
            self.close_viewer();
        }
    }
}

/// A picture that became a PNG says so in its name.
fn drawn_name(name: &str, bytes: &[u8]) -> String {
    if !bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        return name.to_owned();
    }
    let stem = match name.rfind('.') {
        Some(dot) if dot > 0 => &name[..dot],
        _ => name,
    };
    format!("{stem}.png")
}
