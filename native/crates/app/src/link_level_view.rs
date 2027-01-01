//! What agents may do on a machine that is linked: one list with a sign, a name and a meaning for each
//! level, and what the chosen one means under it. All places that ask have it: the dialog of one
//! link, that of several, the card of an agent that asks, and the hand-off (`LinkAccessPicker.tsx`).

use rune::{El, Icon, icon};
use rune_kit::{Placement, Select, SelectOption};
use talia_native_client::linking::{ACCESS, ACCESS_LIMIT};

use crate::choose::access_sign;
use crate::icons;
use crate::look::Look;
use crate::settings_page::outlined;

/// How wide the list is: a window of 400 points has room for it.
const WIDE: f32 = 320.0;
/// All five levels with two lines each. In a lower window they scroll.
const HIGH: f32 = 360.0;

/// Cannot take work.
const READ_ONLY: &str = "read-only";

fn sign(level: &str) -> &'static Icon {
    match level {
        READ_ONLY => &icons::EYE,
        other => access_sign(other),
    }
}

/// The list, with the level that is chosen. What opens, closes and chooses is the place's. `works`:
/// work is sent over the link that is made, which the lowest level cannot take.
pub(crate) fn list(key: impl Into<String>, chosen: &str, works: bool, look: &Look) -> Select {
    let options: Vec<SelectOption> = { ACCESS.iter() }
        .filter(|(id, ..)| !works || *id != READ_ONLY)
        .map(|(id, name, meaning)| SelectOption::new(*id, *name).detail(*meaning))
        .collect();
    let ink = look.muted;
    Select::options(key, options)
        // One reads what a level means before choosing it, as in the web app. The list goes to the
        // right from its button, so that it stays on the dialog.
        .explains()
        .menu_width(WIDE)
        .max_height(HIGH)
        .placement(Placement::BottomStart)
        .current(Some(chosen))
        .icon(sign(chosen))
        .option_leading(move |one| Some(icon(sign(one.id), 14.0).color(ink)))
}

/// The button of the list, with the line that other lists have.
pub(crate) fn button(look: &Look, select: El) -> El {
    outlined(look, select)
}

/// What the chosen one means, and what none of them allows.
pub(crate) fn meaning(access: &str) -> String {
    let found = { ACCESS.iter() }.find(|(id, ..)| *id == access);
    let meaning = found.map_or("", |(.., meaning)| meaning);
    format!("{meaning} {ACCESS_LIMIT}")
}

/// The level with this id.
pub(crate) fn level(id: &str) -> Option<&'static str> {
    { ACCESS.iter() }.find(|one| one.0 == id).map(|one| one.0)
}
