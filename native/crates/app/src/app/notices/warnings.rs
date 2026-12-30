//! Warnings that the server's configuration gives rise to (`KeybindingsUpdateToast`).

use talia_native_client::freeze;

use super::Notice;
use crate::app::Main;

impl Main {
    /// Says once why the server was away, when it tells of a freeze (`HostFreezeToastCoordinator`).
    pub(crate) fn warn_of_freeze(&mut self) {
        let told = freeze::told(self.server_config().value(), self.machine_name());
        let Some(told) = told.filter(|told| self.notices.freeze.as_ref() != Some(&told.at)) else {
            return;
        };
        self.notices.freeze = Some(told.at);
        self.notify(Notice::warning(told.title).text(told.words));
    }

    /// Says once that the keybindings file cannot be read as written, with the way to it. Another
    /// problem, or the same one after the file was fine, is said again.
    pub(crate) fn warn_of_keybindings(&mut self) {
        let config = self.server_config();
        let problem = config.keybindings_problem().map(str::to_owned);
        if problem == self.notices.keybindings {
            return;
        }
        let file = config.value()["keybindingsConfigPath"]
            .as_str()
            .filter(|path| !path.is_empty())
            .map(str::to_owned);
        self.notices.keybindings.clone_from(&problem);
        let Some(message) = problem else {
            return;
        };
        let mut notice = Notice::warning("Invalid keybindings configuration").text(message);
        // As in the web app: no button where there is no editor to open it with.
        if let Some(file) = file.filter(|_| self.preferred_editor().is_some()) {
            notice = notice.keeping("Open keybindings.json", move |main, _| {
                main.open_path(&file, None, "Unable to open keybindings file");
            });
            notice = notice.kept_goes();
        }
        self.notify(notice);
    }
}
