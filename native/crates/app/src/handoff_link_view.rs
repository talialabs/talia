//! What the hand-off card shows of a machine that has to be linked first: the lines of the list,
//! what is said and picked, and "Link and move". The state is `app/handoff_link.rs`.

use rune::{El, col, row};
use rune_kit::{Select, SelectOption};
use talia_native_client::linking::{ACCESS, ACCESS_LIMIT};
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::App;
use crate::app::handoff_request::{Form, List};
use crate::handoff_card::list;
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
    let meaning = ACCESS.iter().find(|(id, ..)| *id == form.access());
    let meaning = meaning.map_or("", |(.., meaning)| meaning);
    Some(
        col()
            .key("link-first")
            .gap(8.0)
            .child(words(look, said))
            .child(row().key("access-label").child(words(look, ACCESS_NAME)))
            .child(
                row().key("access").child(
                    access_list(item, form)
                        .disabled(off)
                        .build_trigger(&look.kit),
                ),
            )
            .child(
                row()
                    .key("access-meaning")
                    .child(words(look, format!("{meaning} {ACCESS_LIMIT}"))),
            ),
    )
}

const ACCESS_NAME: &str = "What agents here may do there";

/// The list of levels, without the one that cannot take work.
pub(crate) fn access_list(item: &str, form: &Form) -> Select {
    let options = (ACCESS.iter())
        .filter(|(id, ..)| *id != "read-only")
        .map(|(id, label, meaning)| SelectOption::new(*id, *label).detail(*meaning))
        .collect();
    list(item, form, List::Access, ACCESS_NAME, options).current(Some(form.access()))
}

/// "Link and move", where the card is on a machine that is not linked.
pub(crate) fn button(item: &str, form: &Form, off: bool, look: &Look) -> Option<El> {
    form.link.chosen.as_ref()?;
    let item = item.to_owned();
    let button = Button::new("Link and move")
        .variant(Variant::Default)
        .size(Size::Xs)
        .disabled(off || form.link_destination().is_none())
        .build(look.paint())
        .on_press(move |app: &mut App| app.link_and_move(&item))
        .key("move");
    Some(button)
}
