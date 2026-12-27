//! The pointer, the keys and the clipboard, from the app to the program.

use std::collections::HashSet;
use std::fs::File;
use std::io::{self, Read as _, Write as _};
use std::os::fd::{AsFd as _, OwnedFd};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use wayland_server::Resource as _;
use wayland_server::backend::ObjectId;
use wayland_server::protocol::{
    wl_data_device, wl_data_offer, wl_data_source, wl_keyboard, wl_pointer,
};

use crate::drag::{Drag, Has};
use crate::keys::{Board, Held, of_name};
use crate::state::{Role, State};
use crate::{Button, Heard, Press};

/// WebKitGTK goes four pixels for each that a wheel or a finger is said to have gone.
const PIXELS_TO_ONE: f64 = 4.0;

/// What a clipboard's text is called, the usual name first.
const TEXTS: [&str; 3] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"];
/// More is not taken from the program.
const MOST_COPIED: u64 = 64 << 20;

#[derive(Debug, Default)]
pub(crate) struct Seat {
    pub(crate) pointers: Vec<wl_pointer::WlPointer>,
    pub(crate) keyboards: Vec<wl_keyboard::WlKeyboard>,
    pub(crate) devices: Vec<wl_data_device::WlDataDevice>,
    board: Board,
    /// The window the pointer is over, and its place there.
    pub(crate) pointer: Option<(u32, f64, f64)>,
    /// The surface that was told so.
    entered: Option<ObjectId>,
    /// The buttons that are down. The surface they were pressed on has the pointer until none is.
    pressed: HashSet<u32>,
    keys: HashSet<u32>,
    /// The modifiers the program was told last.
    held: u32,
    /// The window that is to have the keys.
    focused: Option<u32>,
    /// The one that knows it.
    focus: Option<ObjectId>,
    /// Whose the clipboard is, when the program has it.
    source: Option<wl_data_source::WlDataSource>,
    /// What the person copied in the program, which has more of it than the text.
    copied: Arc<Mutex<Option<String>>>,
    /// What the person drags, and what they dropped and its place has not taken yet.
    pub(crate) drag: Option<Drag>,
    pub(crate) dropped: Option<(wl_data_offer::WlDataOffer, wl_data_source::WlDataSource)>,
}

impl Seat {
    /// The button that things are dragged with is down.
    pub(crate) fn holds_first(&self) -> bool {
        self.pressed.contains(&code(Button::Left))
    }
}

fn code(button: Button) -> u32 {
    match button {
        Button::Left => 0x110,
        Button::Right => 0x111,
        Button::Middle => 0x112,
        Button::Back => 0x113,
        Button::Forward => 0x114,
    }
}

impl State {
    pub(crate) fn pointer(&mut self, window: u32, x: f64, y: f64, held: Held) {
        self.hold(held);
        self.seat.pointer = Some((window, x, y));
        if self.seat.drag.is_some() {
            return self.drags();
        }
        self.point(true);
    }

    /// No surface has the pointer while something is dragged.
    pub(crate) fn leave_surface(&mut self) {
        let serial = self.serial();
        let Some(left) = self.seat.entered.take() else {
            return;
        };
        if let Some(left) = self.surfaces.get(&left) {
            for pointer in &self.seat.pointers {
                pointer.leave(serial, &left.resource);
                end(pointer);
            }
        }
    }

    pub(crate) fn pointer_left(&mut self, window: u32) {
        // With a button down the program still hears of it, as on a desktop.
        let is_here = self.seat.pointer.is_some_and(|(over, ..)| over == window);
        if is_here && self.seat.pressed.is_empty() {
            self.seat.pointer = None;
            self.point(false);
        }
    }

    /// Tells the surface under the pointer of it.
    fn point(&mut self, moved: bool) {
        let place = self.seat.pointer;
        let held = { self.seat.entered.clone() }.filter(|_| !self.seat.pressed.is_empty());
        let over = place.and_then(|(window, x, y)| match held {
            Some(id) => {
                let (_, [left, top]) = self.place(&id)?;
                Some((id, x - f64::from(left), y - f64::from(top)))
            }
            None => self.at(window, x, y),
        });
        let (serial, time) = (self.serial(), self.time());
        let now = over.as_ref().map(|(id, ..)| id.clone());
        let entered = std::mem::replace(&mut self.seat.entered, now.clone());
        let is_new = entered != now;
        for pointer in &self.seat.pointers {
            if is_new && let Some(left) = entered.as_ref().and_then(|id| self.surfaces.get(id)) {
                pointer.leave(serial, &left.resource);
            }
            if let Some((id, x, y)) = &over
                && let Some(surface) = self.surfaces.get(id)
            {
                if is_new {
                    pointer.enter(serial, &surface.resource, *x, *y);
                } else if moved {
                    pointer.motion(time, *x, *y);
                }
            }
            end(pointer);
        }
    }

    /// What is under the pointer may be another surface now.
    pub(crate) fn surface_changed(&mut self) {
        let Some((window, x, y)) = self.seat.pointer else {
            return self.tell_focus();
        };
        let now = self.at(window, x, y).map(|(id, ..)| id);
        if self.seat.pressed.is_empty() && now != self.seat.entered {
            self.point(false);
        }
        self.tell_focus();
    }

    /// The window under the pointer is closed: a button that is let go now is let go elsewhere.
    pub(crate) fn window_gone(&mut self, window: u32) {
        if { self.seat.pointer }.is_some_and(|(over, ..)| over == window) {
            self.seat.pointer = None;
            self.seat.pressed.clear();
        }
    }

    pub(crate) fn surface_gone(&mut self, id: &ObjectId) {
        self.dragged_over_gone(id);
        if self.seat.entered.as_ref() == Some(id) {
            self.seat.entered = None;
            self.seat.pressed.clear();
        }
        if self.seat.focus.as_ref() == Some(id) {
            self.seat.focus = None;
        }
        self.surface_changed();
    }

    pub(crate) fn button(&mut self, button: Button, down: bool, held: Held) {
        self.hold(held);
        let button = code(button);
        let known = if down {
            if self.close_menus() {
                return;
            }
            self.seat.pressed.insert(button)
        } else {
            self.seat.pressed.remove(&button)
        };
        if self.seat.drag.is_some() {
            if !self.seat.holds_first() {
                self.end_drag(true);
            }
            return;
        }
        if !known || self.seat.entered.is_none() {
            // A drag that was called off left the button down, and the pointer nowhere.
            if !down {
                self.surface_changed();
            }
            return;
        }
        let (serial, time) = (self.serial(), self.time());
        let state = if down {
            wl_pointer::ButtonState::Pressed
        } else {
            wl_pointer::ButtonState::Released
        };
        for pointer in &self.seat.pointers {
            pointer.button(serial, time, button, state);
            end(pointer);
        }
        if !down {
            self.surface_changed();
        }
    }

    /// A press beside the open menus closes them, and does nothing else.
    fn close_menus(&mut self) -> bool {
        let is_menu = |id: &ObjectId| {
            let role = self.surfaces.get(id).map(|surface| &surface.role);
            matches!(role, Some(Role::Menu { .. }))
        };
        if self.seat.entered.as_ref().is_some_and(is_menu) {
            return false;
        }
        let mut closed = false;
        for id in self.over.iter().rev() {
            let role = self.surfaces.get(id).map(|surface| &surface.role);
            if let Some(Role::Menu {
                popup, grabs: true, ..
            }) = role
            {
                popup.popup_done();
                closed = true;
            }
        }
        closed
    }

    pub(crate) fn wheel(&mut self, right: f64, down: f64, held: Held) {
        self.hold(held);
        use wl_pointer::{Axis, AxisSource};
        if self.seat.entered.is_none() {
            return;
        }
        let time = self.time();
        for pointer in &self.seat.pointers {
            if pointer.version() >= 5 {
                pointer.axis_source(AxisSource::Finger);
            }
            for (axis, far) in [
                (Axis::HorizontalScroll, right),
                (Axis::VerticalScroll, down),
            ] {
                if far != 0.0 {
                    pointer.axis(time, axis, far / PIXELS_TO_ONE);
                }
            }
            end(pointer);
        }
    }

    /// The program is told which modifiers are down: with a key only while it is down, so that a
    /// Shift that is let go of afterwards is not left behind.
    fn hold(&mut self, held: Held) {
        let mask = held.mask();
        if std::mem::replace(&mut self.seat.held, mask) == mask {
            return;
        }
        let serial = self.serial();
        for keyboard in &self.seat.keyboards {
            keyboard.modifiers(serial, mask, 0, 0, 0);
        }
    }

    pub(crate) fn focus(&mut self, window: u32, focused: bool) {
        if focused {
            self.seat.focused = Some(window);
        } else if self.seat.focused == Some(window) {
            self.seat.focused = None;
        }
        self.tell_focus();
    }

    fn tell_focus(&mut self) {
        let wanted = { self.seat.focused }.and_then(|window| self.window(window).cloned());
        if wanted == self.seat.focus {
            return;
        }
        let serial = self.serial();
        let before = std::mem::replace(&mut self.seat.focus, wanted.clone());
        self.seat.keys.clear();
        self.seat.held = 0;
        let surface = |id: &Option<ObjectId>| {
            let surface = id.as_ref().and_then(|id| self.surfaces.get(id));
            surface.map(|surface| surface.resource.clone())
        };
        let (before, wanted) = (surface(&before), surface(&wanted));
        for keyboard in &self.seat.keyboards {
            if let Some(before) = &before {
                keyboard.leave(serial, before);
            }
            if let Some(wanted) = &wanted {
                keyboard.enter(serial, wanted, Vec::new());
                keyboard.modifiers(serial, 0, 0, 0, 0);
            }
        }
    }

    pub(crate) fn key(&mut self, press: &Press, down: bool, held: Held) {
        if self.seat.drag.is_some() && matches!(press, Press::Name(name) if name == "Escape") {
            if down {
                self.end_drag(false);
            }
            return;
        }
        match press {
            Press::Name(name) => {
                if let Some(key) = of_name(name) {
                    self.stroke(key, down, held);
                }
            }
            Press::Text(text) => {
                let mut signs = text.chars();
                let one = signs.next().filter(|_| signs.next().is_none());
                let is_chord = held.ctrl || held.alt || held.logo;
                for sign in text.chars() {
                    let (key, shift, is_new) = self.seat.board.key(sign);
                    if is_new {
                        for keyboard in &self.seat.keyboards {
                            self.give_map(keyboard);
                        }
                        // With a new map no modifier is down.
                        self.seat.held = 0;
                    }
                    let shift = if is_chord { held.shift } else { shift };
                    let held = Held { shift, ..held };
                    match one {
                        Some(_) => self.stroke(key, down, held),
                        // Several at once are no key that is held.
                        None if down => {
                            self.stroke(key, true, held);
                            self.stroke(key, false, held);
                        }
                        None => {}
                    }
                }
            }
        }
    }

    fn stroke(&mut self, key: u32, down: bool, held: Held) {
        if self.seat.focus.is_none() {
            return;
        }
        // The program repeats no key by itself: a key that is told again is pressed again.
        let was_down = if down {
            !self.seat.keys.insert(key)
        } else {
            self.seat.keys.remove(&key)
        };
        if !down && !was_down {
            return;
        }
        self.hold(held);
        let (serial, time) = (self.serial(), self.time());
        let state = |down| {
            if down {
                wl_keyboard::KeyState::Pressed
            } else {
                wl_keyboard::KeyState::Released
            }
        };
        for keyboard in &self.seat.keyboards {
            if down && was_down {
                keyboard.key(serial, time, key, state(false));
            }
            keyboard.key(serial, time, key, state(down));
        }
        if !down {
            self.hold(Held::default());
        }
    }

    /// The keyboard's map, in memory the program may read.
    pub(crate) fn give_map(&self, keyboard: &wl_keyboard::WlKeyboard) {
        let mut map = self.seat.board.map().into_bytes();
        map.push(0);
        let flags = rustix::fs::MemfdFlags::CLOEXEC;
        let file = rustix::fs::memfd_create("talia-keys", flags).map_err(io::Error::from);
        let written = file.and_then(|file| {
            let mut file = File::from(file);
            file.write_all(&map)?;
            Ok(file)
        });
        match written {
            Ok(file) => {
                let size = u32::try_from(map.len()).unwrap_or(0);
                keyboard.keymap(wl_keyboard::KeymapFormat::XkbV1, file.as_fd(), size);
            }
            Err(error) => eprintln!("talia: the web engine has no keyboard: {error}"),
        }
    }

    /// The program has something to be copied; its text is asked for.
    pub(crate) fn copied(&mut self, source: &wl_data_source::WlDataSource) {
        if !self.shows {
            return;
        }
        if let Some(before) = self.seat.source.replace(source.clone())
            && before != *source
        {
            before.cancelled();
        }
        let has = source.data::<Mutex<Has>>();
        let Some(has) = has.map(|has| has.lock().unwrap_or_else(PoisonError::into_inner)) else {
            return;
        };
        let Some(name) = TEXTS
            .iter()
            .find(|name| has.names.iter().any(|one| one == *name))
        else {
            return;
        };
        let Ok((from, to)) = io::pipe() else { return };
        source.send((*name).to_owned(), to.as_fd());
        let (heard, copied) = (Arc::clone(&self.heard), Arc::clone(&self.seat.copied));
        // Ours of the writing end is closed when the message is out: the source keeps a copy.
        drop(to);
        let _ = thread::Builder::new().spawn(move || {
            let mut text = Vec::new();
            if from.take(MOST_COPIED).read_to_end(&mut text).is_ok() && !text.is_empty() {
                let text = String::from_utf8_lossy(&text).into_owned();
                *copied.lock().unwrap_or_else(PoisonError::into_inner) = Some(text.clone());
                heard(Heard::Copied(text));
            }
        });
    }

    pub(crate) fn clipboard(&mut self, text: String) {
        let copied = Arc::clone(&self.seat.copied);
        let mut copied = copied.lock().unwrap_or_else(PoisonError::into_inner);
        // Its own words: the program has them, and with more than the text.
        if copied.as_ref() == Some(&text) {
            return;
        }
        *copied = None;
        // Else it goes on pasting its own.
        if let Some(source) = self.seat.source.take() {
            source.cancelled();
        }
        let text: Arc<str> = text.into();
        for device in &self.seat.devices {
            let Some(client) = device.client() else {
                continue;
            };
            let offer = client.create_resource::<wl_data_offer::WlDataOffer, Arc<str>, Self>(
                &self.handle,
                device.version(),
                Arc::clone(&text),
            );
            let Ok(offer) = offer else { continue };
            device.data_offer(&offer);
            for name in TEXTS {
                offer.offer(name.to_owned());
            }
            device.selection(Some(&offer));
        }
    }
}

/// Writes the text for the program, which may read it slowly.
pub(crate) fn give(text: Arc<str>, to: OwnedFd) {
    let _ = thread::Builder::new().spawn(move || {
        // It may have closed it.
        let _ = File::from(to).write_all(text.as_bytes());
    });
}

fn end(pointer: &wl_pointer::WlPointer) {
    if pointer.version() >= 5 {
        pointer.frame();
    }
}
