//! The first start: what is drawn of the server on this computer.

use rune::{El, col, text};
use rune_kit::{Button, ButtonVariant};
use talia_native_client::first_run::Status;

use crate::app::App;
use crate::look::{Look, SMALL, TINY};

/// What the pairing screen says of it while no server is paired.
pub(crate) fn pairing(app: &App, look: &Look) -> Option<El> {
    if !app.here.looked_after() && app.here.trouble().is_none() {
        return None;
    }
    let said = |words: &'static str| text(words).font(SMALL).color(look.muted).wrap();
    let part = col().key("here").gap(8.0);
    Some(match &app.here.status {
        None | Some(Status::Starting) => part
            .role("status")
            .child(said("Starting talia on this computer…")),
        Some(Status::Failed { reason, lines }) => part
            .child(
                text(reason.as_str())
                    .role("alert")
                    .font(SMALL.lh(19.0))
                    .color(look.failed)
                    .wrap(),
            )
            .children((!lines.is_empty()).then(|| {
                text(lines.join("\n"))
                    .font(TINY)
                    .color(look.muted)
                    .wrap_anywhere()
            }))
            .child(
                Button::new("Try again")
                    .variant(ButtonVariant::Contrast)
                    .on_press(|app: &mut App| app.retry_here())
                    .build(&look.kit)
                    .key("here-retry"),
            ),
        // Signed in, and the sign-in is gone: the server was removed here.
        Some(Status::Ready { .. }) => part.child(
            Button::new("Connect to this computer")
                .variant(ButtonVariant::Contrast)
                .on_press(|app: &mut App| app.connect_here())
                .build(&look.kit)
                .key("here-connect"),
        ),
    })
}
