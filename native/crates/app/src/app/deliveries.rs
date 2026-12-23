//! The dialog of the requests a task's webhook took: the list, asked when it is opened and when
//! "Refresh" is pressed, and one request of it.

use serde_json::Value;
use talia_native_client::Call;
use talia_native_client::deliveries::{self, Delivery, Summary};
use talia_native_client::scheduled;
use talia_native_client::time::Millis;

use super::Main;

pub struct Deliveries {
    task: String,
    /// Tells the dialog's answers from those of one that was closed.
    number: u64,
    /// None until the server has said it.
    list: Option<Vec<Summary>>,
    list_error: Option<String>,
    listing: bool,
    /// The delivery that is shown alone.
    picked: Option<String>,
    one: Option<Delivery>,
    one_error: Option<String>,
}

impl Deliveries {
    #[must_use]
    pub fn task(&self) -> &str {
        &self.task
    }

    #[must_use]
    pub fn list(&self) -> Option<&[Summary]> {
        self.list.as_deref()
    }

    #[must_use]
    pub fn listing(&self) -> bool {
        self.listing
    }

    #[must_use]
    pub fn picked(&self) -> Option<&str> {
        self.picked.as_deref()
    }

    /// The picked delivery, once the server has said it.
    #[must_use]
    pub fn one(&self) -> Option<&Delivery> {
        self.one.as_ref()
    }

    /// Why what is shown could not be had.
    #[must_use]
    pub fn error(&self) -> Option<&str> {
        match self.picked {
            Some(_) => self.one_error.as_deref(),
            None => self.list_error.as_deref(),
        }
    }

    /// When an age in the dialog reads differently next.
    pub(super) fn changes_at(&self, now: Millis) -> Option<Millis> {
        let shown = match &self.picked {
            Some(_) => self.one.iter().map(|one| &one.summary).collect(),
            None => self.list.iter().flatten().collect::<Vec<_>>(),
        };
        (shown.iter())
            .filter_map(|one| one.received)
            .map(|then| now + scheduled::relative_changes_in(then, now))
            .min()
    }
}

impl Main {
    #[must_use]
    pub fn deliveries(&self) -> Option<&Deliveries> {
        self.scheduled.deliveries.as_deref()
    }

    pub fn open_deliveries(&mut self, task: &str) {
        self.close_task_menu();
        self.scheduled.saves += 1;
        self.scheduled.deliveries = Some(Box::new(Deliveries {
            task: task.to_owned(),
            number: self.scheduled.saves,
            list: None,
            list_error: None,
            listing: false,
            picked: None,
            one: None,
            one_error: None,
        }));
        self.ask_deliveries();
    }

    pub fn close_deliveries(&mut self) {
        self.scheduled.deliveries = None;
    }

    /// Asks for the list; the one from before stays until the answer.
    pub fn ask_deliveries(&mut self) {
        let Some(dialog) = &mut self.scheduled.deliveries else {
            return;
        };
        if std::mem::replace(&mut dialog.listing, true) {
            return;
        }
        let number = dialog.number;
        let call = Call::read(deliveries::LIST, deliveries::list_of(&dialog.task));
        self.call(call, move |main, answer| {
            let Some(dialog) = main.delivery_dialog(number) else {
                return;
            };
            dialog.listing = false;
            match answer {
                Ok(answer) => {
                    dialog.list = Some(deliveries::read_list(&answer));
                    dialog.list_error = None;
                }
                Err(refusal) => dialog.list_error = Some(refusal.text),
            }
        });
    }

    fn delivery_dialog(&mut self, number: u64) -> Option<&mut Deliveries> {
        let dialog = self.scheduled.deliveries.as_deref_mut();
        dialog.filter(|dialog| dialog.number == number)
    }

    pub fn pick_delivery(&mut self, id: &str) {
        let Some(dialog) = &mut self.scheduled.deliveries else {
            return;
        };
        dialog.picked = Some(id.to_owned());
        dialog.one = None;
        dialog.one_error = None;
        let number = dialog.number;
        let call = Call::read(deliveries::GET, deliveries::one_of(&dialog.task, id));
        let id = id.to_owned();
        self.call(call, move |main, answer: Result<Value, _>| {
            let dialog = main.delivery_dialog(number);
            // Another can have been picked since.
            let Some(dialog) = dialog.filter(|one| one.picked.as_deref() == Some(id.as_str()))
            else {
                return;
            };
            match answer {
                Ok(answer) => match deliveries::read_one(&answer) {
                    Some(one) => dialog.one = Some(one),
                    None => {
                        dialog.one_error = Some("This app cannot read the delivery.".to_owned());
                    }
                },
                Err(refusal) => dialog.one_error = Some(refusal.text),
            }
        });
    }

    /// Back to the list.
    pub fn leave_delivery(&mut self) {
        if let Some(dialog) = &mut self.scheduled.deliveries {
            dialog.picked = None;
            dialog.one = None;
            dialog.one_error = None;
        }
    }
}
