//! The parts every screen of the app is made of. Each has its sizes, its states and its movement
//! here and nowhere else, so that a menu, a switch or a list is the same wherever it stands.
//!
//! Nothing here knows the app, a server or a thread. A part draws with a [`Paint`] and gives back
//! an element; who asks for it sets its key, its name and what a press does. Where `rune-kit` has
//! the part, it is used, and only its look is set here.
//!
//! What moves, and when, is one rule for all ([`news`]).

pub mod badge;
pub mod button;
pub mod checkbox;
pub mod choice_card;
pub mod choices;
pub mod command;
pub mod dialog;
pub mod empty;
pub mod fold;
pub mod group;
pub mod keys;
pub mod link;
pub mod list;
pub mod menu;
pub mod news;
pub mod notice;
mod paint;
pub mod picks;
pub mod popover;
pub mod searched;
pub mod select;
pub mod steps;
pub mod surface;
pub mod switch;
pub mod tooltip;
pub mod values;
pub mod wait;

pub use paint::{Kept, Paint};
