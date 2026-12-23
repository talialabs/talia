//! A message that stays while the server brings over the threads of the version before.

use serde_json::{Value, json};
use talia_native_client::{Follow, News, restoring, updates};

use super::Main;
use super::notices::Notice;

/// The message's number, while there is one.
#[derive(Default)]
pub struct State(Option<u64>);

impl Main {
    /// The server tells it to everyone who connects, for as long as it runs.
    pub(crate) fn watch_restoring(&mut self) {
        let follow = Follow::always(updates::LIFECYCLE, json!({}));
        self.follow(follow, |main, news| match news {
            News::Values(events) => {
                for event in &events {
                    main.restoring_heard(event);
                }
            }
            // A new connection says it again if it still runs.
            News::Again | News::Ended(_) => main.restored(),
        });
    }

    /// One event of the lifecycle stream. Scenes give their own.
    pub fn restoring_heard(&mut self, event: &Value) {
        match restoring::read(event) {
            Some(Some(count)) => {
                if self.restoring.0.is_none() {
                    let notice = Notice::loading(restoring::TITLE)
                        .text(restoring::words(count))
                        .stays();
                    self.restoring.0 = Some(self.notify(notice));
                }
            }
            Some(None) => self.restored(),
            None => {}
        }
    }

    fn restored(&mut self) {
        if let Some(number) = self.restoring.0.take() {
            self.dismiss_notice(number);
        }
    }
}
