//! A web address the app is opened with (`DesktopWebLinkCoordinator`): a pull request's opens as
//! the pull request, any other is a page, as before.

use talia_native_client::links;
use talia_native_client::workflows::Pull;

use super::Main;

impl Main {
    /// A pull request's address opens as the pull request, where Settings says so and a project
    /// here has the repository. Nothing but the parts of the address is kept, and it only shows.
    pub(super) fn open_web_link(&mut self, address: String) {
        let found = self
            .opens_pulls_here()
            .then(|| links::pull_target(&address, &self.projects(), None, false))
            .flatten();
        let Some(found) = found else {
            self.ask_web_page(address);
            return;
        };
        let pull = Pull {
            project: found.project,
            host: Some(found.host),
            repository: found.repository,
            number: found.number,
        };
        self.leave_for_link(move |main| {
            main.show_pull_page(pull);
            main.outside.moved.start();
        });
    }
}
