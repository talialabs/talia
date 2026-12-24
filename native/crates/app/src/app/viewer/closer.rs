//! Looking closely at the opened picture (`ZoomableImage.tsx`): how large it is drawn, and what a
//! press, a pinch and a drag do to it.

use rune::Tx;

use crate::app::Main;

/// Key of what the picture is moved in.
pub const AREA: &str = "viewer-area";
/// The most a fitted picture is enlarged.
const MOST: f32 = 8.0;
/// What "Zoom in" and "Zoom out" change it by, and what a press on it does.
const STEP: f32 = 1.5;
const PRESSED: f32 = 2.0;
/// The room kept for the bar and the tiles.
const KEPT_FREE: f32 = 200.0;
/// How far an arrow key moves an enlarged picture.
const ARROW: f32 = 40.0;
/// A press that moved farther than this moved the picture.
pub const STILL: f32 = 4.0;

/// The most room a picture may take in a window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Room {
    pub wide: f32,
    pub high: f32,
}

impl Room {
    #[must_use]
    pub fn of((wide, high): (f32, f32)) -> Self {
        let margin = if wide >= 640.0 { 96.0 } else { 0.0 };
        Self {
            wide: (wide * 0.92 - margin).max(1.0),
            high: (high * 0.86).min(high - KEPT_FREE).max(1.0),
        }
    }
}

/// What is asked of the size.
#[derive(Clone, Copy, Debug)]
pub enum Zoom {
    In,
    Out,
    /// Back to fitted.
    Fit,
    /// A press on the picture: closer, or back.
    Press,
    /// One pixel of the picture on one point.
    Own,
    By(f32),
}

/// How the picture is looked at. A window of another size fits it anew.
#[derive(Debug, Default)]
pub struct Closer {
    /// 1 is fitted.
    zoom: f32,
    room: Option<Room>,
    /// How far it is moved, as the window last said.
    pan: [f32; 2],
    press: Option<Press>,
}

#[derive(Clone, Copy, Debug)]
struct Press {
    /// Where the pointer went down on the picture.
    at: [f32; 2],
    /// How far the picture was moved then.
    pan: [f32; 2],
    /// The second of two: it moves the picture and does not change its size again.
    again: bool,
}

/// The sizes of a picture as it is drawn.
#[derive(Clone, Copy, Debug)]
pub struct Drawn {
    /// Points to one pixel of the picture.
    pub scale: f32,
    /// 1 is fitted.
    pub zoom: f32,
    pub size: [f32; 2],
    /// The part of the window it is seen through.
    pub frame: [f32; 2],
}

impl Drawn {
    /// `drawing` is one that is drawn sharp at every size, and so is enlarged to the room.
    fn of([wide, high]: [f32; 2], drawing: bool, zoom: f32, room: Room) -> Self {
        let most = if drawing { f32::INFINITY } else { 1.0 };
        let fit = (room.wide / wide).min(room.high / high).min(most);
        let scale = fit * zoom;
        let size = [wide * scale, high * scale];
        Self {
            scale,
            zoom,
            size,
            frame: [size[0].min(room.wide), size[1].min(room.high)],
        }
    }

    #[must_use]
    pub fn can_zoom_in(&self) -> bool {
        self.zoom < MOST
    }

    #[must_use]
    pub fn can_zoom_out(&self) -> bool {
        self.zoom > 1.0
    }
}

impl Closer {
    fn zoom_in(&self, room: Room) -> f32 {
        if self.room == Some(room) {
            self.zoom.max(1.0)
        } else {
            1.0
        }
    }
}

impl super::Open {
    /// The size of the shown picture in a room, once it is here.
    #[must_use]
    pub fn drawn(&self, room: Room) -> Option<Drawn> {
        let full = self.tile().full.as_ref()?;
        let (wide, high) = full.shown.natural;
        let drawing = matches!(self.entry().origin, super::Origin::Diagram { .. });
        // While something is drawn on it, it is seen whole.
        let zoom = match self.drawing {
            Some(_) => 1.0,
            None => self.closer.zoom_in(room),
        };
        Some(Drawn::of([wide, high], drawing, zoom, room))
    }
}

impl Main {
    /// Changes the size of the opened picture. The point `at` of its frame, or the middle, stays
    /// where it is.
    pub fn zoom_viewed(&mut self, room: Room, how: Zoom, at: Option<[f32; 2]>, tx: &mut Tx) {
        let Some(open) = self.viewer_mut().filter(|open| open.drawing.is_none()) else {
            return;
        };
        let Some(before) = open.drawn(room) else {
            return;
        };
        let own = before.zoom / before.scale;
        let zoom = match how {
            Zoom::In => before.zoom * STEP,
            Zoom::Out => before.zoom / STEP,
            Zoom::Press if before.zoom > 1.0 => 1.0,
            Zoom::Press => PRESSED,
            Zoom::Fit => 1.0,
            Zoom::Own => own,
            Zoom::By(factor) => before.zoom * factor,
        };
        let most = if matches!(how, Zoom::Own) {
            MOST.max(own)
        } else {
            MOST.max(before.zoom)
        };
        let zoom = zoom.clamp(1.0, most);
        if (zoom - before.zoom).abs() < f32::EPSILON {
            return;
        }
        let closer = &mut open.closer;
        let pan = if closer.room == Some(room) {
            closer.pan
        } else {
            [0.0; 2]
        };
        *closer = Closer {
            zoom,
            room: Some(room),
            pan,
            press: None,
        };
        let Some(after) = open.drawn(room) else {
            return;
        };
        // The frame grows from its middle.
        let to = [0, 1].map(|side| {
            let point = at.map_or(before.frame[side] / 2.0, |at| at[side]);
            let place = (pan[side] + point) / before.zoom * after.zoom;
            let moved = place - point - (after.frame[side] - before.frame[side]) / 2.0;
            moved.clamp(0.0, (after.size[side] - after.frame[side]).max(0.0))
        });
        open.closer.pan = to;
        tx.instant();
        tx.scroll_to_instant(AREA, to[0], to[1]);
    }

    /// The window moved the picture.
    pub fn viewed_moved(&mut self, pan: [f32; 2]) {
        if let Some(open) = self.viewer_mut() {
            open.closer.pan = pan;
        }
    }

    /// The pointer went down on the picture.
    pub fn press_viewed(&mut self, at: [f32; 2], again: bool) {
        if let Some(open) = self.viewer_mut() {
            let pan = open.closer.pan;
            open.closer.press = Some(Press { at, pan, again });
        }
    }

    /// The pointer went up. Where it was pressed is kept only for a press that stayed.
    pub fn release_viewed(&mut self, stayed: bool) {
        if let Some(open) = self.viewer_mut()
            && !stayed
        {
            open.closer.press = None;
        }
    }

    /// Where the picture was pressed, once, if that changes its size.
    pub fn take_viewed_press(&mut self) -> Option<[f32; 2]> {
        let press = self.viewer_mut()?.closer.press.take()?;
        (!press.again).then_some(press.at)
    }

    /// The window has this room now. Another one than the picture was enlarged in fits it anew.
    pub fn viewed_in(&mut self, room: Room) {
        if let Some(open) = self.viewer_mut()
            && open.closer.room.is_some_and(|before| before != room)
        {
            open.closer = Closer::default();
        }
    }

    /// Moves the picture with the pointer, which is `by` from where it went down.
    pub fn drag_viewed(&mut self, room: Room, by: [f32; 2], tx: &mut Tx) {
        let Some(open) = self.viewer() else {
            return;
        };
        let enlarged = open.drawn(room).is_some_and(|drawn| drawn.can_zoom_out());
        if let (true, Some(Press { pan: from, .. })) = (enlarged, open.closer.press) {
            tx.scroll_to_instant(AREA, (from[0] - by[0]).max(0.0), (from[1] - by[1]).max(0.0));
        }
    }

    /// An arrow key moves an enlarged picture. False where there is nothing to move, and the key
    /// goes to the next picture.
    pub fn step_viewed(&mut self, room: Room, [x, y]: [f32; 2], tx: &mut Tx) -> bool {
        let Some(open) = self.viewer() else {
            return false;
        };
        let Some(drawn) = open.drawn(room).filter(Drawn::can_zoom_out) else {
            return false;
        };
        if x != 0.0 && drawn.size[0] <= drawn.frame[0] {
            return false;
        }
        let [left, top] = open.closer.pan;
        let to = [(left + x * ARROW).max(0.0), (top + y * ARROW).max(0.0)];
        tx.scroll_to_instant(AREA, to[0], to[1]);
        true
    }
}
