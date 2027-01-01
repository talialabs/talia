// Written by native/scripts/part-values. Not to be changed by hand.
//! The named values the parts are built from, read out of the web app's code; refurnish
//! (MIT) lies on top. Behind each stands where it is from. The colours are the app's own.
//! Each part has its file; all are named from here.

mod badge;
mod button;
mod checkbox;
mod choice_card;
mod choices;
mod command;
mod control;
mod corners;
mod curves;
mod dialog;
mod empty;
mod fold;
mod group;
mod keys;
mod link;
mod list;
mod menu;
mod notice;
mod picks;
mod popover;
mod searched;
mod sizes;
mod steps;
mod surface;
mod switch;
mod tooltip;
mod words;

pub use badge::*;
pub use button::*;
pub use checkbox::*;
pub use choice_card::*;
pub use choices::*;
pub use command::*;
pub use control::*;
pub use corners::*;
pub use curves::*;
pub use dialog::*;
pub use empty::*;
pub use fold::*;
pub use group::*;
pub use keys::*;
pub use link::*;
pub use list::*;
pub use menu::*;
pub use notice::*;
pub use picks::*;
pub use popover::*;
pub use searched::*;
pub use sizes::*;
pub use steps::*;
pub use surface::*;
pub use switch::*;
pub use tooltip::*;
pub use words::*;

/// The web app's commit they were read at.
pub const WEB: &str = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
