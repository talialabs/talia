//! The player of a video or a sound that has a tab of its own: a file of the host, or one that came
//! with a message (`WorkspaceVideoPreview`, `AttachmentFilePreview`).
//!
//! It is one of [`super::players`], and goes with its tab: another tab in the same place pauses it. It
//! is not the one that the conversation may have of the same file.

use talia_native_client::file_tools;
use talia_native_client::pictures::{self, Media};
use talia_native_client::{Call, attached};

use super::Main;
use super::right::Surface;

const TAB: &str = "\0tab:";

pub(super) fn is_of_tab(key: &str) -> bool {
    key.starts_with(TAB)
}

/// What the pane keeps the player of this tab of `thread` under. None for what is no video or sound.
fn player_of(thread: &str, surface: &Surface) -> Option<(String, Media)> {
    let (name, of) = match surface {
        Surface::File(path) => (path, path),
        Surface::Attachment { id, name } => (name, id),
        _ => return None,
    };
    let media = pictures::played(name)?;
    let kind = matches!(surface, Surface::File(_));
    let kind = if kind { "file" } else { "attachment" };
    Some((format!("{TAB}{kind}:{thread}\0{of}"), media))
}

impl Main {
    /// Whether the tab of this file has a player.
    #[must_use]
    pub fn plays_file(&self, path: &str) -> bool {
        self.plays_media() && pictures::played(path).is_some()
    }

    /// The key and the kind of the player that the tab `surface` has. None where nothing plays: the
    /// file is told of as any other then.
    pub(crate) fn player_of_tab(&self, surface: &Surface) -> Option<(String, Media)> {
        let thread = self.thread_id().filter(|_| self.plays_media())?;
        player_of(thread, surface)
    }

    /// The one of the tab that the pane shows.
    pub(super) fn tab_player(&self) -> Option<String> {
        Some(self.player_of_tab(self.surface()?)?.0)
    }

    /// Asks for the player of the file `of` (its folder and its path) that the pane shows, `anew`
    /// when it was not shown before. False when no player plays such a file.
    pub(super) fn follow_file_player(&mut self, of: &(String, String), anew: bool) -> bool {
        let Some((key, media)) = self.player_of_tab(&Surface::File(of.1.clone())) else {
            return false;
        };
        if let Some(thread) = self.thread_id() {
            let begun = self.view.shell.thread(thread).is_none();
            let call = file_tools::played_address(thread, &of.0, &of.1, begun);
            self.want_tab_player(key, media, call, anew);
        }
        true
    }

    /// The same for a file of a message, which never changes.
    pub(super) fn follow_attached_player(&mut self, id: &str, name: &str) -> bool {
        let surface = Surface::Attachment {
            id: id.to_owned(),
            name: name.to_owned(),
        };
        let Some((key, media)) = self.player_of_tab(&surface) else {
            return false;
        };
        self.want_tab_player(key, media, attached::ask(id), false);
        true
    }

    fn want_tab_player(&mut self, key: String, media: Media, call: Call, anew: bool) {
        if self.seen.players.is_lost(&key) {
            // Its own button asks again, and so does showing it again.
            if anew {
                self.reopen_player(&key);
            }
            return;
        }
        match self.seen.is_placed(&key) {
            None => self.play_from(key, media, call),
            Some(true) if anew => self.ask_for_change(key, media, call),
            Some(_) => {}
        }
    }

    /// The file may have been written since it was got. One that was not goes on where it stands.
    fn ask_for_change(&mut self, key: String, media: Media, call: Call) {
        self.call(call.clone(), move |main, answer| {
            let Ok(answer) = answer else { return };
            let now = answer["fileRevision"].as_str();
            let changed = now.is_some() && now != main.seen.players.revision(&key);
            // Its tab may have been closed since.
            if changed && main.seen.is_placed(&key).is_some() {
                main.seen.forget_player(&key);
                main.play_from(key, media, call);
            }
        });
    }

    /// The tree is shown in the place of the file `path` of a narrow pane, or the file again. A player
    /// that is not seen is not heard.
    pub(crate) fn browse_in_place(&mut self, path: Option<String>) {
        if path.is_some() {
            self.one_at_a_time.set(true);
        }
        self.browsing = path;
        self.hush_behind_tree();
    }

    /// Whether the tree stands in the place of the file that the pane shows.
    pub(super) fn tree_hides_file(&self) -> bool {
        let Some(Surface::File(path)) = self.surface() else {
            return false;
        };
        self.one_at_a_time.get() && self.browsing.as_ref() == Some(path)
    }

    /// The same for its player, which may fill the window meanwhile and is seen then.
    pub(super) fn tree_hides_player(&self, key: &str) -> bool {
        let full = self.players.full.as_ref();
        self.tree_hides_file() && full.is_none_or(|(_, full, _)| full != key)
    }

    /// The tree has come into the place of the file or has left it, by its button or because the pane
    /// is as wide as it is now. A player is paused and stays so; a web page goes on as it was.
    pub(crate) fn hush_behind_tree(&mut self) {
        if let Some(key) = self.tab_player()
            && self.tree_hides_player(&key)
        {
            self.pause_player(&key);
        }
        if let Some(web) = self.file_web() {
            web.quiet(self.tree_hides_file());
        }
    }

    /// The file `path` is drawn, hidden by the tree where `browsing`. What is given is another
    /// number when it is another file than the one the tree hid: it does not begin where that one
    /// was left.
    pub(crate) fn file_turn(&self, path: &str, browsing: bool) -> u32 {
        let mut drawn = self.file_drawn.borrow_mut();
        let (before, was, turn) = &mut *drawn;
        if before != path {
            if *was || browsing {
                *turn = turn.wrapping_add(1);
            }
            path.clone_into(before);
        }
        *was = browsing;
        *turn
    }

    /// A file of a message is opened: one that could not be had is asked for again.
    pub(super) fn forget_lost_player(&mut self, surface: &Surface) {
        let Some((key, _)) = self.player_of_tab(surface) else {
            return;
        };
        self.every_pane(|main| {
            if main.seen.players.is_lost(&key) {
                main.seen.forget_player(&key);
            }
        });
    }

    /// Its tab has gone.
    pub(super) fn forget_tab_player(&mut self, thread: &str, surface: &Surface) {
        let Some((key, _)) = player_of(thread, surface) else {
            return;
        };
        self.every_pane(|main| {
            if main.tab_player().as_deref() != Some(&key) {
                main.seen.forget_player(&key);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only a window that was made smaller brings the tree under a film that fills it.
    #[test]
    fn a_film_that_fills_the_window_is_not_hidden_by_the_tree() {
        use crate::app::App;
        use crate::player_scenes::{CLIP, set_up_tab};

        let folder = std::env::temp_dir().join("talia-native-film-and-tree");
        let mut app = App::new(talia_native_client::Store::new(folder), || 0);
        set_up_tab(&mut app, false, CLIP);
        let main = app.main_mut().expect("the main screen");
        let key = main.tab_player().expect("a player");
        main.browsing = Some(CLIP.to_owned());
        main.one_at_a_time.set(false);
        assert!(!main.tree_hides_player(&key), "it stands beside the film");
        main.one_at_a_time.set(true);
        assert!(main.tree_hides_player(&key));
        main.fill_with_player(&key, "the film");
        assert!(!main.tree_hides_player(&key) && main.tree_hides_file());
        main.close_full_player();
        assert!(main.tree_hides_player(&key));
    }

    #[test]
    fn a_name_is_taken_as_the_disk_has_it() {
        let file = |path: &str| player_of("t1", &Surface::File(path.to_owned()));
        let video = file("/srv/clips/50% #2?.MP4").expect("a video");
        assert_eq!(video.1, Media::Video);
        assert!(is_of_tab(&video.0));
        assert_eq!(
            file("a/horn.flac").map(|(_, media)| media),
            Some(Media::Audio)
        );
        for other in ["mp4", "clip.mp4.txt", "clip.mp4/notes", "a.png"] {
            assert_eq!(file(other), None, "{other}");
        }
    }
}
