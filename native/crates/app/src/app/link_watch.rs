//! The threads that a pull request or an issue is linked from are right after a link is made or
//! taken away, by an agent, on another machine or here: the server says so
//! (`linkedThreadChanges` of the web app's `state/pullRequestRefreshes.ts`), and the lists on
//! the screen are asked for again. It knows them itself, so its host is not asked.

use talia_native_client::News;
use talia_native_client::pull_refresh;

use super::Main;

#[derive(Default)]
pub(super) struct State {
    following: Option<u64>,
}

impl Main {
    /// Begun with the first page that shows such a list. An older server cannot say it: there they
    /// are read with their page alone.
    pub(super) fn follow_linked_threads(&mut self) {
        let can = &self.server_config().value()["environment"]["capabilities"];
        if self.link_watch.following.is_some() || can["linkedThreadRefreshes"] != true {
            return;
        }
        let number = self.follow(pull_refresh::follow_links(), |main, news| match news {
            // What was said while there was no connection was missed.
            News::Again | News::Values(_) => {
                main.pull_links_told();
                main.issue_links_told();
            }
            News::Ended(why) => main.ended_with(why.as_ref(), Self::forget_linked_threads),
        });
        self.link_watch.following = Some(number);
    }

    fn forget_linked_threads(&mut self) {
        self.link_watch.following = None;
    }
}
