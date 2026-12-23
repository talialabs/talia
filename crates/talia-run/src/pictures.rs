//! A finished answer says how large its pictures are, so that clients keep
//! their place while they load.

use std::sync::Arc;
use std::time::Duration;

use talia_contracts::{
    OrchestrationV2ConversationMessageRole as Role, OrchestrationV2MessageMediaSizes as Sizes,
};
use talia_model::TurnItem;
use talia_provider::AdapterEvent;

use crate::job::Job;

/// A file that hangs, as on a network that is gone, must not hold up the turn.
const LONGEST: Duration = Duration::from_secs(2);

impl Job {
    /// `withMessageMediaSizes`: the event, with the sizes when it ends an answer
    /// that shows pictures and does not say them.
    pub async fn with_picture_sizes(&self, mut event: AdapterEvent) -> AdapterEvent {
        let (text, sizes) = match &mut event {
            AdapterEvent::MessageUpdated(message)
                if message.role == Role::Assistant && !message.streaming =>
            {
                (&message.text, &mut message.media_sizes)
            }
            AdapterEvent::TurnItemUpdated { item, .. } => match &mut **item {
                TurnItem::AssistantMessage(item) if !item.streaming => {
                    (&item.text, &mut item.media_sizes)
                }
                _ => return event,
            },
            _ => return event,
        };
        if sizes.is_none()
            && let Some(read) = self.picture_sizes(text).await
        {
            *sizes = Some(Some(read));
        }
        event
    }

    async fn picture_sizes(&self, markdown: &str) -> Option<Sizes> {
        let reader = Arc::clone(self.services.media_sizes.get()?);
        let (markdown, folder) = (markdown.to_owned(), self.records.folder.clone());
        // In a task of its own: a stuck reader can fail to give way.
        let read = tokio::spawn(async move { reader.read(&markdown, &folder).await });
        let stop = read.abort_handle();
        let clock = &self.services.env().clock;
        let Some(read) = talia_prims::clock::timeout(&**clock, LONGEST, read).await else {
            stop.abort();
            return None;
        };
        read.ok().flatten()
    }
}
