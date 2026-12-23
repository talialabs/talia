//! What puts an annotation of a page into the message: its chip into the field, its picture with
//! the others, and the sending of it.

use rune::Tx;
use talia_native_client::browser_draw::{self, Annotation};
use talia_native_client::send::{LARGEST_PICTURE, Picture};

use crate::app::Main;
use crate::app::notices::Notice;

impl Main {
    /// Whether an annotation could go with a message now: the field holds the thread's own words.
    #[must_use]
    pub fn takes_drawing(&self) -> bool {
        self.thread_id().is_some()
            && self.new_draft().is_none()
            && self.with_pane(self.talk_pane(), |main| {
                main.editing_queued().is_none() && main.asking.is_none()
            }) == Some(true)
    }

    /// The chip into the thread's field, the marked picture with the others, where there is one.
    pub(super) fn add_annotation(
        &mut self,
        thread: &str,
        annotation: &Annotation,
        picture: Option<((u32, u32), Vec<u8>)>,
    ) -> bool {
        let name = browser_draw::picture_name(&annotation.id);
        let picture = match picture {
            None => None,
            Some((size, rgba)) => {
                match png(size, &rgba).and_then(|bytes| Picture::new(&name, bytes)) {
                    Some(picture) => Some(picture),
                    None => {
                        let most = LARGEST_PICTURE / (1024 * 1024);
                        self.notify(Notice::error(format!(
                            "The picture of the page is over {most} MB. \
                             Make the panel smaller and try again."
                        )));
                        return false;
                    }
                }
            }
        };
        let record = browser_draw::record(annotation);
        let link = browser_draw::link(&record);
        self.in_message_of(thread, |main| {
            let words = main.draft_words();
            let words = words.trim_end();
            let words = if words.is_empty() {
                format!("{link} ")
            } else {
                format!("{words} {link} ")
            };
            main.set_draft_words(&words);
        });
        // Kept with the other records of what words link to: it goes with them and with the draft.
        self.keep_records(vec![record]);
        if let Some(picture) = picture {
            self.attach(picture);
        }
        true
    }

    /// Sends the message of a thread, from its conversation.
    pub(super) fn send_from(&mut self, thread: &str, tx: &mut Tx) {
        // A message goes from its conversation, which comes back where the page has its place.
        if self.pane_of(thread).is_none() {
            self.open_thread(thread);
        }
        if let Some(pane) = self.pane_of(thread) {
            self.in_pane(pane, |main| main.send(tx));
        }
    }
}

fn png((width, height): (u32, u32), rgba: &[u8]) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(rgba).ok()?;
    writer.finish().ok()?;
    Some(bytes)
}
