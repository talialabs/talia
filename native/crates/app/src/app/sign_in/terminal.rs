//! The terminal of a sign-in whose login program asks in one (`ProviderAuthTerminal.tsx`). Its
//! screen, keys and pointer are those of the app's other terminals.
//!
//! What is typed here can be a password or a code: it goes into a call that is never printed, and
//! what is said of a call that failed is one of two fixed sentences.

use std::collections::VecDeque;
use std::rc::Rc;

use rune::{KeyEvent, PointerPress};
use serde_json::Value;
use talia_native_client::sign_in::{self, Feed, Step};
use talia_native_client::terminal::{Reading, Screen, Size, Vt};
use talia_native_client::{Call, NOT_REACHED, Refusal};

use crate::app::Main;
use crate::app::terminal::{Did, Hand, Meant, meant};

/// The server no longer takes input for it.
const GONE: &str = "The provider sign-in terminal is no longer available.";
/// It could not be told at all.
const UNSENT: &str = "Could not send input to the provider sign-in terminal.";

pub struct Terminal {
    /// The attempt and the step it asks in.
    flow: String,
    interaction: String,
    /// Which one it is: an answer about an earlier one says nothing of this.
    number: u64,
    vt: Vt,
    /// What is drawn: made anew after each change.
    pub screen: Rc<Screen>,
    /// How much of the program's output the screen has had.
    written: u64,
    /// How wide a letter is, and the room for them with the height of a line.
    cell: Option<f32>,
    area: Option<(f32, f32, f32)>,
    /// The size the server was last told.
    told: Option<Size>,
    /// What waits for the input before it.
    queue: VecDeque<Value>,
    sending: bool,
    hand: Hand,
    /// The web address under the pointer.
    link: Option<Reading>,
    /// The menu of a right click.
    menu: Option<PointerPress>,
}

fn is_size(payload: &Value) -> bool {
    !payload["response"]["size"].is_null()
}

/// What a key of the terminal asks of the view.
pub enum Typed {
    /// Not the program's.
    No,
    Done,
    Copy(String),
    /// Read the clipboard and give it to [`Main::sign_in_paste`].
    Paste,
}

impl Terminal {
    fn new(flow: String, interaction: String, number: u64) -> Self {
        let vt = Vt::new(Size::default());
        Self {
            flow,
            interaction,
            number,
            screen: Rc::new(vt.screen()),
            vt,
            written: 0,
            cell: None,
            area: None,
            told: None,
            queue: VecDeque::new(),
            sending: false,
            hand: Hand::default(),
            link: None,
            menu: None,
        }
    }

    fn redraw(&mut self) {
        self.screen = Rc::new(self.vt.screen());
    }

    /// Takes the output the server has now, and returns what the screen answers to it.
    fn hear(&mut self, output: &str, offset: u64) -> String {
        let reply = match sign_in::terminal_feed(output, offset, self.written) {
            Feed::Nothing => return String::new(),
            Feed::More(more) => self.vt.feed(more),
            // A screen that had nothing answers what it is asked; one that is written anew has
            // answered before.
            Feed::Anew(all) if self.written == 0 => self.vt.feed(all),
            Feed::Anew(all) => {
                self.vt.restart(all);
                String::new()
            }
        };
        self.written = offset;
        self.link = None;
        self.redraw();
        reply
    }

    /// The grid that fits the room, once both are measured.
    fn fit(&self) -> Option<Size> {
        let (cell, (wide, high, line)) = (self.cell?, self.area?);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a grid"
        )]
        let (cols, rows) = ((wide / cell) as u16, (high / line) as u16);
        (cols >= 2 && rows >= 1).then(|| Size::new(cols.min(500), rows.min(200)))
    }

    #[must_use]
    pub fn cell_width(&self) -> Option<f32> {
        self.cell
    }

    /// The cells of the link under the pointer, by row.
    #[must_use]
    pub fn link(&self) -> &[(u16, u16, u16)] {
        self.link.as_ref().map_or(&[], |link| &link.spans)
    }

    #[must_use]
    pub fn menu(&self) -> Option<PointerPress> {
        self.menu
    }

    #[must_use]
    pub fn selected(&self) -> Option<String> {
        self.vt.selected()
    }
}

impl Main {
    /// The terminal the sign-in shows now.
    #[must_use]
    pub fn sign_in_terminal(&self) -> Option<&Terminal> {
        let auth = self.sign_in.auth.as_ref()?;
        matches!(auth.step, Some(Step::Terminal { .. }))
            .then_some(())
            .and(self.sign_in.terminal.as_ref())
    }

    /// A terminal's number, for what answers later.
    #[must_use]
    pub fn sign_in_terminal_number(&self) -> Option<u64> {
        self.sign_in_terminal().map(|terminal| terminal.number)
    }

    fn terminal_step(&mut self) -> Option<&mut Terminal> {
        self.sign_in_terminal()?;
        self.sign_in.terminal.as_mut()
    }

    /// A state of the sign-in has come: the terminal is made, given what is new, or goes.
    pub(super) fn hear_sign_in_terminal(&mut self) {
        let Some(auth) = self.sign_in.auth.as_ref() else {
            return;
        };
        let asked = match (&auth.step, &auth.flow) {
            (
                Some(Step::Terminal {
                    id: interaction,
                    output,
                    offset,
                }),
                Some(flow),
            ) if auth.active() => Some((flow, interaction, output, *offset)),
            _ => None,
        };
        let Some((flow, interaction, output, offset)) = asked else {
            // What was said of its input goes with it: the attempt's own words come now.
            let had = self.sign_in.terminal.take().is_some();
            if had && matches!(self.sign_in.error.as_deref(), Some(GONE | UNSENT)) {
                self.sign_in.error = None;
            }
            return;
        };
        let same = self
            .sign_in
            .terminal
            .as_ref()
            .is_some_and(|one| one.flow == *flow && one.interaction == *interaction);
        if !same {
            self.sign_in.terminals += 1;
            let made = Terminal::new(flow.clone(), interaction.clone(), self.sign_in.terminals);
            self.sign_in.terminal = Some(made);
        }
        let Some(terminal) = self.sign_in.terminal.as_mut() else {
            return;
        };
        let reply = terminal.hear(output, offset);
        if !reply.is_empty() {
            self.send_to_sign_in(&reply);
        }
        self.fit_sign_in_terminal();
    }

    /// The connection was lost: nothing typed before it is sent after it, and the server is told
    /// the size again.
    pub(super) fn lose_sign_in_terminal(&mut self) {
        if let Some(terminal) = &mut self.sign_in.terminal {
            terminal.queue.clear();
            terminal.told = None;
            terminal.menu = None;
        }
    }

    /// The view has measured a letter.
    pub fn sign_in_terminal_cell(&mut self, wide: f32) {
        if let Some(terminal) = self.terminal_step()
            && wide > 0.0
        {
            terminal.cell = Some(wide);
            self.fit_sign_in_terminal();
        }
    }

    /// The view has measured the room for the letters; `line` is how high one is.
    pub fn sign_in_terminal_area(&mut self, wide: f32, high: f32, line: f32, dark: bool) {
        if let Some(terminal) = self.terminal_step() {
            terminal.vt.dark = dark;
            terminal.area = Some((wide, high, line));
            self.fit_sign_in_terminal();
        }
    }

    fn fit_sign_in_terminal(&mut self) {
        let Some(id) = self.sign_in_followed() else {
            return;
        };
        let Some(terminal) = self.terminal_step() else {
            return;
        };
        let Some(size) = terminal.fit() else { return };
        if terminal.told == Some(size) {
            return;
        }
        terminal.told = Some(size);
        terminal.vt.resize(size);
        terminal.redraw();
        let payload = sign_in::terminal_size(
            &id,
            &terminal.flow,
            &terminal.interaction,
            size.cols,
            size.rows,
        );
        // Of the sizes of a window that is being dragged only the last one is needed.
        if terminal.queue.back().is_some_and(is_size) {
            terminal.queue.pop_back();
        }
        terminal.queue.push_back(payload);
        self.send_next_to_sign_in();
    }

    /// Queues what goes to the program, in the parts the server takes.
    fn send_to_sign_in(&mut self, data: &str) {
        let Some(id) = self.sign_in_followed() else {
            return;
        };
        let Some(terminal) = self.terminal_step() else {
            return;
        };
        let parts = sign_in::terminal_parts(data)
            .into_iter()
            .map(|part| sign_in::terminal_data(&id, &terminal.flow, &terminal.interaction, part));
        let parts: Vec<Value> = parts.collect();
        terminal.queue.extend(parts);
        self.send_next_to_sign_in();
    }

    /// One input at a time, in order.
    fn send_next_to_sign_in(&mut self) {
        let Some(terminal) = self.sign_in.terminal.as_mut() else {
            return;
        };
        if terminal.sending {
            return;
        }
        let Some(payload) = terminal.queue.pop_front() else {
            return;
        };
        terminal.sending = true;
        let number = terminal.number;
        let call = Call::change(sign_in::RESPOND, payload).private();
        self.call(call, move |main, answer| {
            main.sign_in_terminal_sent(number, answer);
        });
    }

    fn sign_in_terminal_sent(&mut self, number: u64, answer: Result<Value, Refusal>) {
        let Some(terminal) = self.sign_in.terminal.as_mut() else {
            return;
        };
        if terminal.number != number {
            return;
        }
        terminal.sending = false;
        if let Err(refusal) = answer {
            // What was typed after it is dropped; the size is nobody's typing and still goes.
            terminal.queue.retain(is_size);
            let words = if refusal.tag == NOT_REACHED {
                UNSENT
            } else {
                GONE
            };
            self.sign_in.error = Some(words.to_owned());
        }
        self.send_next_to_sign_in();
    }

    /// Typed or pasted: the screen goes to its end and nothing stays selected.
    fn type_into_sign_in(&mut self, data: &str) {
        let Some(terminal) = self.terminal_step() else {
            return;
        };
        terminal.vt.scroll_to_end();
        terminal.vt.clear_selection();
        terminal.redraw();
        self.send_to_sign_in(data);
    }

    /// A key while the terminal has the keyboard. Tab stays the app's, so that the keyboard can
    /// leave.
    pub fn sign_in_key(&mut self, event: &KeyEvent) -> Typed {
        if event.key == rune::Key::Tab {
            return Typed::No;
        }
        let Some(terminal) = self.terminal_step() else {
            return Typed::No;
        };
        match meant(&mut terminal.vt, event) {
            // There is no search here.
            Meant::Not | Meant::Find => Typed::No,
            Meant::Done => Typed::Done,
            Meant::Copy(words) => Typed::Copy(words),
            Meant::Paste => Typed::Paste,
            Meant::Scrolled => {
                terminal.redraw();
                Typed::Done
            }
            Meant::Send(data) => {
                self.type_into_sign_in(&data);
                Typed::Done
            }
        }
    }

    /// Text from the clipboard, for the terminal it was asked for: it goes in as one.
    pub fn sign_in_paste(&mut self, number: u64, text: &str) {
        let Some(terminal) = self.terminal_step() else {
            return;
        };
        if terminal.number != number || text.is_empty() {
            return;
        }
        let data = terminal.vt.paste(text);
        self.type_into_sign_in(&data);
    }

    fn sign_in_pointer_did(&mut self, did: Did) {
        if did.redraw
            && let Some(terminal) = self.terminal_step()
        {
            terminal.redraw();
        }
        if let Some(data) = did.send {
            self.send_to_sign_in(&data);
        }
    }

    /// The pointer is over a cell: a web address there is underlined.
    pub fn sign_in_point(&mut self, col: u16, row: u16) {
        if let Some(terminal) = self.terminal_step() {
            let readings = terminal.vt.link_at(col, row, None);
            terminal.link =
                { readings.into_iter() }.find(|one| one.url && sign_in::is_web_address(&one.text));
        }
    }

    pub fn sign_in_unpoint(&mut self) {
        if let Some(terminal) = self.terminal_step() {
            terminal.link = None;
        }
    }

    pub fn sign_in_press(&mut self, at: (u16, u16, bool), clicks: u32, shift: bool) {
        self.sign_in_point(at.0, at.1);
        let Some(terminal) = self.terminal_step() else {
            return;
        };
        // A click on a link opens it; with Shift, or twice, it selects as elsewhere.
        if !terminal.vt.takes_mouse() && !shift && clicks <= 1 && terminal.link.is_some() {
            terminal.hand.press_link(at.0, at.1);
            return;
        }
        let did = terminal.hand.press(&mut terminal.vt, at, clicks, shift);
        self.sign_in_pointer_did(did);
    }

    pub fn sign_in_drag(&mut self, at: (u16, u16, bool), past: i32) {
        if let Some(terminal) = self.terminal_step() {
            let did = terminal.hand.drag(&mut terminal.vt, at, past);
            self.sign_in_pointer_did(did);
        }
    }

    /// Returns the address the browser is to open, after a click on one.
    pub fn sign_in_release(&mut self, at: (u16, u16, bool)) -> Option<String> {
        let terminal = self.terminal_step()?;
        let did = terminal.hand.release(&mut terminal.vt, at);
        if did.link {
            return terminal.link.as_ref().map(|link| link.text.clone());
        }
        self.sign_in_pointer_did(did);
        None
    }

    pub fn sign_in_wheel(&mut self, lines: f32, col: u16, row: u16) {
        if let Some(terminal) = self.terminal_step() {
            let did = terminal.hand.wheel(&mut terminal.vt, lines, col, row);
            if did.redraw {
                terminal.link = None;
            }
            self.sign_in_pointer_did(did);
        }
    }

    pub fn open_sign_in_menu(&mut self, at: PointerPress) {
        if let Some(terminal) = self.terminal_step() {
            terminal.menu = Some(at);
        }
    }

    pub fn close_sign_in_menu(&mut self) {
        if let Some(terminal) = &mut self.sign_in.terminal {
            terminal.menu = None;
        }
    }
}
