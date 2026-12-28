//! What a person does to a page.

use blitz_traits::SmolStr;
use blitz_traits::events::{
    BlitzKeyEvent, BlitzPointerEvent, BlitzPointerId, BlitzWheelDelta, BlitzWheelEvent,
    BlitzWheelPhase, BlitzWheelSource, KeyState, MouseEventButton, MouseEventButtons, Point,
    PointerCoords, PointerDetails, UiEventData,
};
use keyboard_types::{Code, Key, Location, Modifiers};
use serde::{Deserialize, Serialize};

/// The keys held while something else happens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Held {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub meta: bool,
}

impl Held {
    fn modifiers(self) -> Modifiers {
        let all = [
            (self.shift, Modifiers::SHIFT),
            (self.control, Modifiers::CONTROL),
            (self.alt, Modifiers::ALT),
            (self.meta, Modifiers::META),
        ];
        let held = all.into_iter().filter(|(is_held, _)| *is_held);
        held.map(|(_, modifier)| modifier).collect()
    }
}

/// Where the mouse is, in CSS pixels from the page's top left corner.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Mouse {
    pub x: f32,
    pub y: f32,
    /// The buttons that are down, as `MouseEvent.buttons` counts them.
    #[serde(default)]
    pub buttons: u8,
    #[serde(default)]
    pub held: Held,
}

impl Mouse {
    fn coords(self) -> PointerCoords {
        PointerCoords {
            page_x: self.x,
            page_y: self.y,
            screen_x: self.x,
            screen_y: self.y,
            client_x: self.x,
            client_y: self.y,
        }
    }

    fn event(self, button: MouseEventButton) -> BlitzPointerEvent {
        BlitzPointerEvent {
            id: BlitzPointerId::MOUSE,
            is_primary: true,
            coords: self.coords(),
            button,
            buttons: MouseEventButtons::from_bits_truncate(self.buttons),
            mods: self.held.modifiers(),
            details: PointerDetails::default(),
            element: Point::default(),
            active_pointers: std::sync::Arc::default(),
        }
    }
}

/// One thing a person does to a page.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Input {
    Move(Mouse),
    /// The mouse is no longer over the page.
    Leave(Mouse),
    /// A button goes down: 0 is the left one, 1 the middle one, 2 the right one.
    Down(Mouse, u8),
    Up(Mouse, u8),
    /// The wheel turns by this many CSS pixels; positive goes right and down.
    Wheel(Mouse, f64, f64),
    /// A key goes down or up, under the names of `KeyboardEvent`.
    Key {
        down: bool,
        key: String,
        code: String,
        /// What it types, if anything.
        text: Option<String>,
        again: bool,
        held: Held,
    },
    /// The clipboard's text, after [`crate::Told::Paste`].
    Paste(String),
    /// Whether the page has the keyboard.
    Focus(bool),
    /// Where the element is that an address names behind its `#` ([`crate::Told::Found`]).
    Find(String),
}

fn button(number: u8) -> MouseEventButton {
    match number {
        1 => MouseEventButton::Auxiliary,
        2 => MouseEventButton::Secondary,
        3 => MouseEventButton::Fourth,
        4 => MouseEventButton::Fifth,
        _ => MouseEventButton::Main,
    }
}

impl Input {
    /// Where the mouse is, if this says so.
    pub(crate) fn mouse(&self) -> Option<Mouse> {
        match self {
            Self::Move(mouse) | Self::Down(mouse, _) | Self::Up(mouse, _) => Some(*mouse),
            Self::Wheel(mouse, ..) => Some(*mouse),
            _ => None,
        }
    }

    /// None for what is asked of the page and not done to it.
    pub(crate) fn event(self) -> Option<UiEventData> {
        Some(match self {
            Self::Move(mouse) => UiEventData::PointerMove(mouse.event(MouseEventButton::Main)),
            Self::Leave(mouse) => UiEventData::PointerLeave(mouse.event(MouseEventButton::Main)),
            Self::Down(mouse, which) => UiEventData::PointerDown(mouse.event(button(which))),
            Self::Up(mouse, which) => UiEventData::PointerUp(mouse.event(button(which))),
            Self::Wheel(mouse, x, y) => UiEventData::Wheel(BlitzWheelEvent {
                delta: BlitzWheelDelta::Pixels(-x, -y),
                phase: BlitzWheelPhase::Moved,
                source: BlitzWheelSource::Wheel,
                coords: mouse.coords(),
                buttons: MouseEventButtons::from_bits_truncate(mouse.buttons),
                mods: mouse.held.modifiers(),
                element: Point::default(),
            }),
            Self::Key {
                down,
                key,
                code,
                text,
                again,
                held,
            } => {
                let event = BlitzKeyEvent {
                    key: key.parse().unwrap_or(Key::Character(key)),
                    code: code.parse().unwrap_or(Code::Unidentified),
                    modifiers: held.modifiers(),
                    location: Location::Standard,
                    is_auto_repeating: again,
                    is_composing: false,
                    state: if down {
                        KeyState::Pressed
                    } else {
                        KeyState::Released
                    },
                    text: text.map(SmolStr::from),
                };
                if down {
                    UiEventData::KeyDown(event)
                } else {
                    UiEventData::KeyUp(event)
                }
            }
            Self::Paste(text) => UiEventData::Paste(text),
            Self::Focus(true) => UiEventData::WindowFocus,
            Self::Focus(false) => UiEventData::WindowBlur,
            Self::Find(_) => return None,
        })
    }
}
