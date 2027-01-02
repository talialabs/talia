//! What the hand-off card shows of a machine that has to be linked first: the lines of the list,
//! what is said and picked, and "Link and move". The state is `app/handoff_link.rs`.

use rune::{El, col, row};
use rune_kit::{Select, SelectOption};
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::App;
use crate::app::handoff_request::{Form, List};
use crate::handoff_card::{opens, waits};
use crate::link_level_view;
use crate::look::Look;
use crate::sign_in_view::words;

/// The machines of the list that are not linked yet.
pub(crate) fn options(form: &Form) -> impl Iterator<Item = SelectOption> + '_ {
    let linkable = form.link.linkable.iter();
    linkable.map(|(id, label)| SelectOption::new(id.clone(), format!("{label} (not linked yet)")))
}

/// What the link to the chosen machine means, and how much agents may do over it.
pub(crate) fn about(item: &str, form: &Form, off: bool, look: &Look) -> Option<El> {
    let chosen = form.link.chosen.as_ref()?;
    let said = format!(
        "This machine is not linked to {} yet. Moving the thread links them first, with a code \
         this device creates there. Choose what agents here may do there.",
        chosen.label
    );
    Some(
        col()
            .key("link-first")
            .gap(8.0)
            .child(words(look, said))
            .child(row().key("access-label").child(words(look, ACCESS_NAME)))
            .child(
                row().key("access").child(link_level_view::button(
                    look,
                    access_list(item, form, look)
                        .disabled(off)
                        .build_trigger(&look.kit),
                )),
            )
            // No row: there the words would not wrap, and what limits the agents was cut off.
            .child(
                col()
                    .key("access-meaning")
                    .child(words(look, link_level_view::meaning(form.access()))),
            ),
    )
}

const ACCESS_NAME: &str = "What agents here may do there";

/// The list of levels, without the one that cannot take work.
pub(crate) fn access_list(item: &str, form: &Form, look: &Look) -> Select {
    let list = link_level_view::list(format!("handoff-access-{item}"), form.access(), true, look);
    opens(list.label(ACCESS_NAME), item, form, List::Access)
}

/// "Link and move", where the card is on a machine that is not linked. `away`: why it cannot now.
pub(crate) fn button(
    item: &str,
    form: &Form,
    off: bool,
    away: Option<&str>,
    look: &Look,
) -> Option<El> {
    form.link.chosen.as_ref()?;
    let label = "Link and move";
    if let Some(away) = away {
        return Some(waits(look, label, Variant::Default, away).key("move"));
    }
    let item = item.to_owned();
    let button = Button::new(label)
        .variant(Variant::Default)
        .size(Size::Compact)
        .disabled(off || form.link_destination().is_none())
        .build(look.paint())
        .on_press(move |app: &mut App| app.link_and_move(&item))
        .key("move");
    Some(button)
}
