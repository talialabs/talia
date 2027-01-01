//! What a tab shows of a video or a sound: its player, as large as the tab lets it be.

use std::rc::Rc;

use rune::{El, PointerPress, Tx};
use talia_native_client::pictures::Media;

use crate::app::right::Surface;
use crate::app::{App, Main};
use crate::look::Look;
use crate::{media, player_view};

/// Of a file of the host. None for another file.
pub(crate) fn of_file(look: &Look, main: &Main, path: &str) -> Option<El> {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    view(look, main, &Surface::File(path.to_owned()), name)
}

/// Of a file that came with a message.
pub(crate) fn of_attachment(look: &Look, main: &Main, id: &str, name: &str) -> Option<El> {
    let surface = Surface::Attachment {
        id: id.to_owned(),
        name: name.to_owned(),
    };
    view(look, main, &surface, name)
}

fn view(look: &Look, main: &Main, surface: &Surface, name: &str) -> Option<El> {
    let (key, kind) = main.player_of_tab(surface)?;
    let shown = main.player(&key, kind)?;
    let video = kind == Media::Video;
    let path = match surface {
        Surface::File(path) => Some(path.clone()),
        _ => None,
    };
    let menu = video.then(|| {
        let (key, name) = (key.clone(), name.to_owned());
        let open = move |app: &mut App, at: PointerPress, _: &mut Tx| {
            let saves = app.downloads.is_some();
            if let Some(main) = app.main_mut() {
                main.open_tab_video_menu(&key, path.as_deref(), &name, saves, at);
            }
        };
        Rc::new(open) as player_view::Menu
    });
    let address = main.seen().played(&key).map(str::to_owned);
    let again = key.clone();
    let of = player_view::Of {
        name: name.to_owned(),
        caption: name.to_owned(),
        video,
        sent: false,
        open: Rc::new(media::opens(address, move |main| {
            main.reopen_player(&again)
        })),
        save: Some(media::saves_played(&key, name)),
        menu,
        key,
    };
    let inks = player_view::Inks::of(look);
    let shown = player_view::tab((inks, look.paint()), &of, &shown);
    Some(media::in_sight(main, shown, vec![of.key], |_| {}))
}
