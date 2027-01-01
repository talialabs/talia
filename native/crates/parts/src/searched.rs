//! A list with a search field over it (`components/ui/combobox.tsx`), under the button that opens
//! it. The field has the keyboard from the first moment and keeps it: the arrows move a mark from row
//! to row and round the ends, Return takes the marked row, Escape closes. A pointer that moves takes
//! the mark along, so that the row that is seen marked is always the one that Return takes.
//!
//! The mark begins at the chosen row. What is typed leaves the rows that fit, and it is at the first.
//!
//! Tab goes on from the button, and Shift+Tab stops at it ([`goes_on`]).
//!
//! **An open list is always known.** The state of the app has to be [`Hears`], and the list tells it
//! when it is there and when it is gone, wherever it is drawn ([`told`]). So the keys that wait while
//! a list is open cannot act behind one that somebody forgot to name.
//!
//! Only the rows in sight are made, when the window is laid out: what gives the handlers of a page
//! their place has to be given to them too ([`Searched::owned`]).

use std::borrow::Cow;
use std::cell::OnceCell;
use std::rc::Rc;

use rune::memo::anchor_placement;
use rune::{
    Align, AutoComplete, Color, El, GrowthSpec, Icon, Key, KeyEvent, PointerEvent, ScrollSpec,
    Side, TextEdit, Tx, col, el, icon, row, text,
};
use rune_kit::TextInput;

use crate::Paint;
use crate::menu::{Row, font};
use crate::paint::Kept;
use crate::popover::{At, EDGE, as_wide_as, scrim_back, still};
use crate::values::{
    CONTROL_HIGH, FOCUS_INK, MENU_GAP, MENU_HEAD_TEXT, MENU_ICON, MENU_PAD, MENU_ROW_PAD,
    SEARCHED_FIELD, SEARCHED_HIGH, SEARCHED_NONE, SEARCHED_NONE_LINE, SEARCHED_OVER,
    SEARCHED_SAID_HIGH, SEARCHED_SAID_LINE, SEARCHED_SAID_SIDE, SEARCHED_SIDE, SEARCHED_SIGN,
    SEARCHED_SIGN_DOWN, SEARCHED_SIGN_SEEN, SEARCHED_TEXT, SEARCHED_UNDER, SEARCHED_UP,
    SEARCHED_WORDS,
};

/// The state of an app that knows whether a list is open.
pub trait Hears: 'static {
    /// One more is open, or one less.
    fn list_is_open(&mut self, open: bool);
}

/// The key of [`told`].
pub const TOLD: &str = "list-is-told";

/// Lies in an open list and tells the app of it, for as long as it is drawn. It speaks to the window
/// and not to a place in it: what gives the handlers of a page to a pane or a machine leaves this one
/// alone, since a list has to be counted out also where its page went with them.
#[must_use]
pub fn told<A: Hears>() -> El {
    el().key(TOLD)
        .absolute(0.0, 0.0)
        .a11y_hidden()
        .on_mount(|app: &mut A, _: &mut Tx| app.list_is_open(true))
        .on_unmount(|app: &mut A, _: &mut Tx| app.list_is_open(false))
}

/// For Tab in what floats over the window, which comes after all else there: as in the web app it goes
/// on from the button that opened it, and Shift+Tab stops at that one. Where this is true the place
/// closes what floats.
pub fn goes_on(event: &KeyEvent, button: &str, tx: &mut Tx) -> bool {
    let tab = is_tab(event);
    if tab {
        tx.focus(button, true);
        if !event.mods.shift {
            tx.send_key(event.clone());
        }
    }
    tab
}

/// What fits what is typed.
#[derive(Clone, Copy)]
pub struct Fits {
    /// How the words of a row are made alike.
    pub words: fn(&str) -> String,
    /// What is looked for in them: a row that has all of these fits.
    pub typed: fn(&str) -> Vec<String>,
    /// All of these have to be in the row's own words, or all in those under them, or all in what
    /// [`Choice::also`] adds. Otherwise the three are one text.
    pub apart: bool,
}

impl Default for Fits {
    /// What is typed, wherever it is in the words, in great or small letters.
    fn default() -> Self {
        Self {
            words: str::to_lowercase,
            typed: |typed| vec![typed.to_lowercase()],
            apart: false,
        }
    }
}

/// What is typed over an open list, and where its mark is. The place keeps it, and drops it when the
/// list closes.
#[derive(Clone, Debug, Default)]
pub struct Search {
    /// For the places that have nothing else that says it ([`Searched::under`]).
    open: bool,
    query: TextEdit,
    /// The row that the arrows or the pointer marked.
    marked: Option<String>,
    /// It was drawn since it was opened, so that it stands on a side.
    stands: bool,
    /// Tab was pressed in it, and it was not drawn since.
    tabbed: bool,
}

impl Search {
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Opens the list, with nothing typed.
    pub fn open(&mut self) {
        *self = Self {
            open: true,
            ..Self::default()
        };
    }

    pub fn close(&mut self) {
        *self = Self::default();
    }

    /// What is typed, without room around it.
    #[must_use]
    pub fn query(&self) -> &str {
        self.query.text.trim()
    }

    /// As if this had been typed.
    #[must_use]
    pub fn of(words: &str) -> Self {
        Self {
            query: TextEdit::new(words),
            open: true,
            ..Self::default()
        }
    }
}

/// One row of the list.
pub struct Choice {
    id: String,
    row: Row,
    also: String,
    unsearched: bool,
    begins: bool,
}

impl Choice {
    /// `id` is what the place hears when it is taken. The chosen one is a [`Row::choice`] that is on.
    /// One that is [`off`](Row::off) is passed over by the mark.
    #[must_use]
    pub fn new(id: impl Into<String>, row: Row) -> Self {
        Self {
            id: id.into(),
            row,
            also: String::new(),
            unsearched: false,
            begins: false,
        }
    }

    /// It stands there only while nothing is typed, as "All languages" over the languages.
    #[must_use]
    pub fn unsearched(mut self) -> Self {
        self.unsearched = true;
        self
    }

    /// The mark begins here and it is in sight as the list opens, as at a chosen row: for one of
    /// several that can be on. Of more than one the first has it.
    #[must_use]
    pub fn begins(mut self, here: bool) -> Self {
        self.begins = here;
        self
    }

    /// It is found by these words too, beside its own and those under them.
    #[must_use]
    pub fn also(mut self, words: impl Into<String>) -> Self {
        self.also = words.into();
        self
    }
}

type Reach<A> = Rc<dyn for<'a> Fn(&'a mut A) -> &'a mut Search>;
type Act<A> = Rc<dyn Fn(&mut A, &mut Tx)>;
type Take<A> = Rc<dyn Fn(&mut A, &str, &mut Tx)>;
type Owned = Rc<dyn Fn(El) -> El>;
type Means = fn(&str) -> Option<&'static str>;

/// The list, while it is open.
pub struct Searched<A> {
    key: String,
    label: String,
    hint: String,
    name: Option<String>,
    none: String,
    said: Option<String>,
    columns: Option<[String; 2]>,
    choices: Vec<Choice>,
    fits: Fits,
    means: Means,
    owned: Owned,
    wide: Option<f32>,
    off: bool,
    stays: bool,
    side: Side,
    align: Align,
    reach: Reach<A>,
    take: Take<A>,
    more: Option<Take<A>>,
    typed: Option<Act<A>>,
    foot: Option<El>,
    inside: bool,
    close: Act<A>,
    back: Option<Act<A>>,
}

/// The rows as the handlers know them. What fits is asked anew with each key, since two can come
/// before the next drawing: what is typed and the Return after it.
struct Rows {
    key: String,
    rows: Vec<Known>,
    fits: Fits,
    means: Means,
}

struct Known {
    id: String,
    /// What it is found by, and that as it is compared, once something is typed.
    said: Vec<String>,
    words: OnceCell<Vec<String>>,
    off: bool,
    chosen: bool,
}

impl Rows {
    fn key_of(&self, at: usize) -> String {
        option_key(&self.key, &self.rows[at].id)
    }

    /// Those that fit what is typed, the one that it means before the others.
    fn fitting(&self, search: &Search) -> Vec<usize> {
        if search.query().is_empty() {
            return (0..self.rows.len()).collect();
        }
        let typed = (self.fits.typed)(search.query());
        let fits = |at: &usize| {
            let row = &self.rows[*at];
            let alike = || {
                row.said
                    .iter()
                    .map(|said| (self.fits.words)(said))
                    .collect()
            };
            let mut words = row.words.get_or_init(alike).iter();
            words.any(|words| typed.iter().all(|typed| words.contains(typed)))
        };
        let meant = (self.means)(search.query());
        let meant = meant.and_then(|id| self.rows.iter().position(|row| row.id == id));
        let others = (0..self.rows.len()).filter(|at| Some(*at) != meant);
        meant.into_iter().chain(others.filter(fits)).collect()
    }

    /// Those that can be marked, and where among them the mark is.
    fn marked(&self, search: &Search) -> (Vec<usize>, Option<usize>) {
        let mut open = self.fitting(search);
        open.retain(|at| !self.rows[*at].off);
        let find =
            |is_it: &dyn Fn(&Known) -> bool| { open.iter() }.position(|at| is_it(&self.rows[*at]));
        let held = search.marked.as_deref();
        let held = held.and_then(|held| find(&|one| one.id == held));
        let at = held.or_else(|| {
            if search.query().is_empty() {
                find(&|one| one.chosen)
            } else {
                (!open.is_empty()).then_some(0)
            }
        });
        (open, at)
    }
}

/// The key of the row with this id, in the list with this key.
#[must_use]
pub fn option_key(list: &str, id: &str) -> String {
    format!("{list}-option-{id}")
}

impl<A: Hears> Searched<A> {
    /// `key` begins the keys of all there is: the panel is `{key}-content`, its field `{key}-search`,
    /// the box of its rows `{key}-rows`, a row `{key}-option-{id}`, what closes it beside
    /// `{key}-scrim`. `reach` finds the state of the search.
    #[must_use]
    pub fn new(
        key: impl Into<String>,
        label: impl Into<String>,
        choices: Vec<Choice>,
        reach: impl for<'a> Fn(&'a mut A) -> &'a mut Search + 'static,
    ) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            hint: "Search".to_owned(),
            name: None,
            none: "No matches found.".to_owned(),
            said: None,
            columns: None,
            choices,
            fits: Fits::default(),
            means: |_| None,
            owned: Rc::new(|row| row),
            wide: None,
            off: false,
            stays: false,
            side: Side::Bottom,
            align: Align::Start,
            reach: Rc::new(reach),
            take: Rc::new(|_, _, _| {}),
            more: None,
            typed: None,
            foot: None,
            inside: false,
            close: Rc::new(|_, _| {}),
            back: None,
        }
    }

    /// What the empty field says, which is its name too unless it is [`named`](Self::named).
    #[must_use]
    pub fn hint(mut self, words: impl Into<String>) -> Self {
        self.hint = words.into();
        self
    }

    /// What a screen reader calls the field, where that is not its [`hint`](Self::hint).
    #[must_use]
    pub fn named(mut self, words: impl Into<String>) -> Self {
        self.name = Some(words.into());
        self
    }

    /// What stands in place of the rows where none fits.
    #[must_use]
    pub fn none(mut self, words: impl Into<String>) -> Self {
        self.none = words.into();
        self
    }

    /// What is said under the rows, as that there are more.
    #[must_use]
    pub fn said(mut self, words: impl Into<String>) -> Self {
        self.said = Some(words.into());
        self
    }

    /// What the rows have under each other, said over them: their words, and what is at their end. For
    /// rows that have a tick before their words ([`Row::check`]).
    #[must_use]
    pub fn columns(mut self, words: impl Into<String>, end: impl Into<String>) -> Self {
        self.columns = Some([words.into(), end.into()]);
        self
    }

    /// Hears that something else is typed, for a place that asks somebody for the rows that fit. The
    /// [`Search`] has it already. Until they come the list shows what fits of those it has.
    #[must_use]
    pub fn on_typed(mut self, typed: impl Fn(&mut A, &mut Tx) + 'static) -> Self {
        self.typed = Some(Rc::new(typed));
        self
    }

    /// Which rows fit what is typed, where that is not [`Fits::default`].
    #[must_use]
    pub fn fits(mut self, fits: Fits) -> Self {
        self.fits = fits;
        self
    }

    /// The id of the row that what is typed is another name for, as "ts" is for TypeScript: it is the
    /// first then, also where its words do not fit.
    #[must_use]
    pub fn means(mut self, means: fn(&str) -> Option<&'static str>) -> Self {
        self.means = means;
        self
    }

    /// Goes over each row as it is made, which is after the page was: for an app that gives the handlers
    /// of a page their place.
    #[must_use]
    pub fn owned(mut self, owned: impl Fn(El) -> El + 'static) -> Self {
        self.owned = Rc::new(owned);
        self
    }

    /// Without it the list is as wide as its button, and has the least width of a menu.
    #[must_use]
    pub fn wide(mut self, wide: f32) -> Self {
        self.wide = Some(wide);
        self
    }

    /// It cannot be opened now, and is closed if it was open. For [`under`](Self::under).
    #[must_use]
    pub fn off(mut self, off: bool) -> Self {
        self.off = off;
        self
    }

    /// Where it stands: under the button and at its beginning, unless this says another place.
    /// Where there is no room it goes to the other side, and stays there until it is closed.
    #[must_use]
    pub fn at(mut self, side: Side, align: Align) -> Self {
        (self.side, self.align) = (side, align);
        self
    }

    /// A row that is taken leaves it open, with what is typed and the mark as they are: for rows of
    /// which several can be on ([`Row::check`]).
    #[must_use]
    pub fn stays(mut self) -> Self {
        self.stays = true;
        self
    }

    /// Hears the id of the row that is taken, by a press or by Return, after the list was closed.
    /// One that [`stays`](Self::stays) is still open then.
    #[must_use]
    pub fn on_take(mut self, take: impl Fn(&mut A, &str, &mut Tx) + 'static) -> Self {
        self.take = Rc::new(take);
        self
    }

    /// Hears the id of the row that is taken with Shift, by a press or by Return: for a list where that
    /// adds the row to those that are on, or takes it out. The list stays open, unless this closes it.
    #[must_use]
    pub fn on_more(mut self, more: impl Fn(&mut A, &str, &mut Tx) + 'static) -> Self {
        self.more = Some(Rc::new(more));
        self
    }

    /// What stands under the rows with a line over it, and does not scroll with them. Tab goes there
    /// ([`tab_inside`](Self::tab_inside)).
    #[must_use]
    pub fn foot(mut self, foot: Option<El>) -> Self {
        self.inside |= foot.is_some();
        self.foot = foot;
        self
    }

    /// Its rows have buttons ([`Row::end`]): Tab goes from the field to those in sight and to the foot,
    /// and from the last of them on from the button that opened the list, which closes it.
    #[must_use]
    pub fn tab_inside(mut self) -> Self {
        self.inside = true;
        self
    }

    /// Closes it: after a choice, by Escape and by a press beside it. The place gives the keyboard
    /// back to the button here and drops the [`Search`].
    #[must_use]
    pub fn on_close(mut self, close: impl Fn(&mut A, &mut Tx) + 'static) -> Self {
        self.close = Rc::new(close);
        self
    }

    /// Who gets the keyboard from [`under`](Self::under) once it is closed, where that is not the button,
    /// as the text that the list is about.
    #[must_use]
    pub fn back_to(mut self, back: impl Fn(&mut A, &mut Tx) + 'static) -> Self {
        self.back = Some(Rc::new(back));
        self
    }

    /// Closes it and leaves the keyboard where it is, for a place whose [`Search`] says whether the list
    /// is open.
    pub fn closes(&self) -> impl Fn(&mut A) + Clone + 'static + use<A> {
        let reach = Rc::clone(&self.reach);
        move |app| reach(app).close()
    }

    /// The button that opens and closes it, and what [`build`](Self::build) makes while it is open. The
    /// [`Search`] says whether it is, so the place has to keep nothing else and needs no
    /// [`on_close`](Self::on_close). The key of `button` becomes `{key}-trigger`; its look and its name
    /// are the place's.
    #[must_use]
    pub fn under(mut self, paint: Paint, search: &Search, button: El) -> (El, Option<[El; 2]>) {
        let key = format!("{}-trigger", self.key);
        let open = search.open && !self.off;
        let (press, arrow) = (Rc::clone(&self.reach), Rc::clone(&self.reach));
        let button = button.key(key.clone()).expanded(open);
        let button = if self.off {
            button.disabled(true)
        } else {
            button
                .focusable(true)
                .press_on_return()
                .on_key_preview(move |app: &mut A, event: &KeyEvent, tx: &mut Tx| {
                    let ours = matches!(event.key, Key::Down | Key::Up) && is_plain(event);
                    // A key that is held down opens it once.
                    if ours && !open && !tx.key_repeat() {
                        arrow(app).open();
                    }
                    ours
                })
                .on_press(move |app: &mut A, _: &mut Tx| {
                    let search = press(app);
                    if search.open {
                        search.close();
                    } else {
                        search.open();
                    }
                })
        };
        // After it: what takes a press is a button by itself.
        let button = button.role("combobox");
        if !open {
            return (button, None);
        }
        let (close, button_key) = (self.closes(), key.clone());
        let back = self.back.take().unwrap_or_else(|| {
            Rc::new(move |_: &mut A, tx: &mut Tx| tx.focus(button_key.clone(), tx.by_keys()))
        });
        self.close = Rc::new(move |app, tx| {
            close(app);
            back(app, tx);
        });
        (button, Some(self.build(paint, search, &key)))
    }

    /// What closes it on a press beside it, and the panel: both are put into the window's layer, in
    /// this order. `button` is the key of what opened it.
    #[must_use]
    pub fn build(mut self, paint: Paint, search: &Search, button: &str) -> [El; 2] {
        let rows = self.rows();
        let (open, at) = rows.marked(search);
        let marked = at.map(|at| open[at]);
        let field = self.field(paint, search, &rows, marked, button);
        let fitting = rows.fitting(search);
        let none = fitting.is_empty();
        let list = self.list(paint, &rows, fitting, marked);
        // It is in sight as the list opens, or when it comes later. Not again, or what is typed would
        // lead to it.
        let chosen = rows.rows.iter().position(|one| one.chosen);
        let chosen = chosen.filter(|_| search.query().is_empty());
        let sight = el().key("sight").absolute(0.0, 0.0).a11y_hidden();
        let sight = sight.children(chosen.map(|at| {
            let (list, row) = (format!("{}-rows", rows.key), rows.key_of(at));
            let begins = el().key("begins");
            begins.on_mount_any(move |tx| tx.scroll_into_view_in(&*list, &*row))
        }));
        let Self {
            key,
            label,
            close,
            foot,
            inside,
            ..
        } = self;
        // The list may take more of the window then, and its rows no more than they have without.
        let high = foot.is_none().then_some(SEARCHED_HIGH + 2.0 * EDGE);
        let foot = foot.map(|foot| {
            col()
                .key(format!("{key}-foot"))
                .shrink()
                .min_h(0.0)
                .padding(MENU_PAD)
                .border_sides([EDGE, 0.0, 0.0, 0.0], paint.line)
                .child(foot)
        });
        let last = inside.then(|| after_all(button, format!("{key}-search"), &self.reach, &close));
        // It is there without rows too, so that whoever looks for an open list finds one.
        let list = col()
            .key(format!("{key}-rows"))
            .role("listbox")
            .label(label.clone())
            .shrink()
            .min_h(0.0)
            .max_h(SEARCHED_HIGH)
            .padding(if none { 0.0 } else { MENU_PAD })
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(list);
        let quiet = |words: String, size: f32, line: f32, weight: f32| {
            let line = paint.kit.text_size(line);
            let words = text(words).font(font(paint, size, weight).lh(line));
            words.color(paint.muted).wrap()
        };
        // Both stay, with words and without: a screen reader says what changes in one, and not what
        // comes with it.
        let nothing = col().key("none").role("status");
        let nothing = if none {
            let words = quiet(self.none, SEARCHED_TEXT, SEARCHED_NONE_LINE, 400.0);
            nothing
                .padding(SEARCHED_NONE)
                .child(words.align(Align::Center))
        } else {
            nothing
        };
        let said = col().key("said").role("status");
        let said = match self.said {
            Some(words) => said
                .px(SEARCHED_SAID_SIDE)
                .py(SEARCHED_SAID_HIGH)
                .child(quiet(words, MENU_HEAD_TEXT, SEARCHED_SAID_LINE, 500.0)),
            None => said,
        };
        let columns = self.columns.map(|[words, end]| {
            let name = |words: String| quiet(words, MENU_HEAD_TEXT, SEARCHED_SAID_LINE, 500.0);
            // Under the field's line, and over the words and the end of the rows.
            let side = MENU_PAD + MENU_ROW_PAD;
            let columns = row().key("columns").shrink_by(0.0).items_center();
            columns
                .pl(side + MENU_ICON + MENU_GAP)
                .pr(side)
                .pt(SEARCHED_SAID_HIGH)
                .child(name(words).grow(1.0))
                .child(name(end).shrink_by(0.0))
        });
        let content = format!("{key}-content");
        // It stays on the side where it stands, also when what is typed leaves so few rows that they
        // would fit on the other: the field stays under the eyes (Base UI's `lazyFlip`). Rune still
        // knows the side of the list that was open before, which says nothing about this one.
        let side = anchor_placement(&content).filter(|_| search.stands);
        let reach = Rc::clone(&self.reach);
        let stood = el().key("stood").absolute(0.0, 0.0).a11y_hidden();
        let stood = stood.on_mount(move |app: &mut A, _: &mut Tx| reach(app).stands = true);
        let (tabs, moved) = (Rc::clone(&self.reach), Rc::clone(&self.reach));
        let tabbed = search.tabbed.then(|| {
            let tabbed = el().key("tabbed").absolute(0.0, 0.0).a11y_hidden();
            tabbed.on_mount(move |app: &mut A, _: &mut Tx| moved(app).tabbed = false)
        });
        let at = At {
            anchor: button.into(),
            side: side.map_or(self.side, |(side, _)| side),
            align: self.align,
        };
        let escape = Rc::clone(&close);
        let panel = still::<A>(paint, at, "group")
            .key(content)
            .label(label)
            .padding(EDGE)
            // Also where the keyboard is beside the field.
            .on_escape(move |app: &mut A, tx: &mut Tx| escape(app, tx))
            .child(field)
            .children(columns)
            .child(list)
            .child(nothing)
            .child(said)
            .children(foot)
            .children(last)
            .child(told::<A>())
            .child(sight)
            .child(stood)
            .children(tabbed);
        let panel = if inside {
            panel.on_key_preview(move |app: &mut A, event: &KeyEvent, _: &mut Tx| {
                if is_tab(event) {
                    tabs(app).tabbed = true;
                }
                false
            })
        } else {
            panel
        };
        let panel = match high {
            Some(high) => panel.max_h(high),
            None => panel,
        };
        let panel = match self.wide {
            Some(wide) => panel.w(wide),
            // Its field has no width of its own, and one without any cannot have the keyboard.
            None => as_wide_as(panel, button),
        };
        let beside = move |app: &mut A, tx: &mut Tx| close(app, tx);
        [scrim_back(format!("{key}-scrim"), button, beside), panel]
    }

    /// What a press on a row does, and Return on the marked one.
    fn takes(&self) -> Take<A> {
        let take = Rc::clone(&self.take);
        if self.stays {
            return take;
        }
        let close = Rc::clone(&self.close);
        Rc::new(move |app, id, tx| {
            close(app, tx);
            take(app, id, tx);
        })
    }

    /// The rows that fit. Those in sight are made, each time the list scrolls.
    fn list(
        &mut self,
        paint: Paint,
        rows: &Rc<Rows>,
        fitting: Vec<usize>,
        marked: Option<usize>,
    ) -> El {
        let look = Kept::of(paint);
        let choices = std::mem::take(&mut self.choices);
        let take = self.takes();
        let more = self.more.clone();
        let (reach, owned) = (Rc::clone(&self.reach), Rc::clone(&self.owned));
        let (known, rows, fitting) = (Rc::clone(rows), Rc::clone(rows), Rc::new(fitting));
        let keyed = Rc::clone(&fitting);
        col()
            .key("all")
            .w_full()
            .growth(GrowthSpec::default())
            .virtual_rows(
                fitting.len(),
                CONTROL_HIGH,
                move |_: &A, at| Cow::Owned(known.key_of(keyed[at])),
                move |_: &A, place| {
                    let at = fitting[place];
                    let one = &choices[at];
                    let drawn = one.row.clone().listed(look.paint(), marked == Some(at));
                    // Rune knows its place by itself, and the number of all only from this.
                    let drawn = drawn.position_in_set(place + 1, fitting.len());
                    let drawn = drawn.key(rows.key_of(at));
                    if one.row.is_off() {
                        return drawn;
                    }
                    let (take, reach) = (Rc::clone(&take), Rc::clone(&reach));
                    let more = more.clone();
                    let (id, own) = (one.id.clone(), one.id.clone());
                    owned(
                        drawn
                            .on_press(move |app: &mut A, tx: &mut Tx| {
                                let more = more.as_ref().filter(|_| tx.mods().shift);
                                more.unwrap_or(&take)(app, &own, tx);
                            })
                            // After it: what takes a press is a button by itself.
                            .role("option")
                            .on_pointer_move_local(
                                move |app: &mut A, _: PointerEvent, tx: &mut Tx| {
                                    let search = reach(app);
                                    if search.marked.as_ref() == Some(&id) {
                                        tx.live_only();
                                    } else {
                                        search.marked = Some(id.clone());
                                    }
                                },
                            ),
                    )
                },
            )
    }

    fn rows(&self) -> Rc<Rows> {
        let apart = self.fits.apart;
        let known = |one: &Choice| {
            let [words, second] = one.row.said();
            let said = [words, second, &one.also];
            Known {
                id: one.id.clone(),
                said: match apart {
                    // Nothing that is typed is in it.
                    _ if one.unsearched => Vec::new(),
                    true => said.map(str::to_owned).into(),
                    false => vec![said.join(" ")],
                },
                words: OnceCell::new(),
                off: one.row.is_off(),
                chosen: one.begins || one.row.is_chosen(),
            }
        };
        Rc::new(Rows {
            key: self.key.clone(),
            rows: self.choices.iter().map(known).collect(),
            fits: self.fits,
            means: self.means,
        })
    }

    /// The field and the line under it, which is the field's ring as well.
    fn field(
        &self,
        paint: Paint,
        search: &Search,
        rows: &Rc<Rows>,
        marked: Option<usize>,
        button: &str,
    ) -> El {
        let key = format!("{}-search", self.key);
        let first = key.clone();
        let (edit, typed) = (Rc::clone(&self.reach), Rc::clone(&self.reach));
        let (of_typed, hears) = (Rc::clone(rows), self.typed.clone());
        let input = TextInput::new(&search.query)
            .label(self.name.as_ref().unwrap_or(&self.hint).clone())
            .placeholder(self.hint.clone())
            .plain()
            .width(None)
            .height(SEARCHED_FIELD)
            .text_style(font(paint, SEARCHED_TEXT, 400.0))
            .auto_complete(AutoComplete::List)
            .active_descendant(marked.map(|at| rows.key_of(at)))
            .on_edit(move |app: &mut A| &mut edit(app).query)
            .on_change(move |app: &mut A, tx: &mut Tx| {
                let search = typed(app);
                search.marked = None;
                // The best of what fits is the first.
                if let (open, Some(at)) = of_typed.marked(search) {
                    let list = format!("{}-rows", of_typed.key);
                    tx.scroll_into_view_in(list, of_typed.key_of(open[at]));
                }
                if let Some(hears) = &hears {
                    hears(app, tx);
                }
            })
            .build(paint.kit)
            .key(key)
            .on_mount_any(move |tx| tx.focus(first.clone(), false))
            .on_key_preview(self.keys(rows, button));
        let list = format!("{}-rows", self.key);
        let input = typed_into(input, &|field| {
            let field = field.role("combobox").expanded(true);
            field.controls(list.clone())
        });
        // The field of the kit has room of its own before its words.
        let own = paint.kit.metrics.field.map_or(KIT_PAD, |one| one.padding_x);
        let line = if search.query.focused {
            paint.words.alpha(FOCUS_INK)
        } else {
            paint.line
        };
        let sign = icon(&SIGN, SEARCHED_SIGN)
            .color(paint.muted.alpha(SEARCHED_SIGN_SEEN))
            .absolute(0.0, SEARCHED_SIGN_DOWN)
            .a11y_hidden();
        let held = row()
            .h(SEARCHED_FIELD + SEARCHED_UNDER + EDGE)
            .items_start()
            .border_sides([0.0, 0.0, EDGE, 0.0], line)
            .child(sign)
            .child(el().w(SEARCHED_WORDS - own))
            .child(input.grow(1.0).min_w(0.0));
        col()
            .px(SEARCHED_SIDE)
            .pt(SEARCHED_OVER - SEARCHED_UP)
            .pb(SEARCHED_UP)
            .child(held)
    }

    /// What the keys do before the field has them.
    fn keys(
        &self,
        rows: &Rc<Rows>,
        button: &str,
    ) -> impl Fn(&mut A, &KeyEvent, &mut Tx) -> bool + 'static {
        let (reach, take, close) = (Rc::clone(&self.reach), self.takes(), Rc::clone(&self.close));
        let (rows, button, stays) = (Rc::clone(rows), button.to_owned(), self.stays);
        let (more, inside) = (self.more.clone(), self.inside);
        move |app, event, tx| {
            if is_tab(event) {
                if inside && !event.mods.shift {
                    return false;
                }
                close(app, tx);
                return goes_on(event, &button, tx);
            }
            if let Some(more) = more.as_ref().filter(|_| is_more(event)) {
                let search = reach(app);
                let (open, at) = rows.marked(search);
                // Held down it would turn the row on and off.
                if let Some(at) = at.filter(|_| !tx.key_repeat()) {
                    let id = &rows.rows[open[at]].id;
                    // It stays there, also where it was the one that is on.
                    search.marked = Some(id.clone());
                    more(app, id, tx);
                }
                return true;
            }
            if !is_plain(event) {
                return false;
            }
            let down = match event.key {
                Key::Escape => {
                    close(app, tx);
                    return true;
                }
                // Held down it would turn the row on and off.
                Key::Enter if stays && tx.key_repeat() => return true,
                Key::Enter => {
                    let (open, at) = rows.marked(reach(app));
                    // With nothing marked, nobody has chosen.
                    if let Some(at) = at {
                        take(app, &rows.rows[open[at]].id, tx);
                    }
                    return true;
                }
                Key::Down => true,
                Key::Up => false,
                _ => return false,
            };
            let search = reach(app);
            let (open, at) = rows.marked(search);
            let last = open.len().saturating_sub(1);
            let next = match (down, at) {
                (true, Some(at)) if at < last => at + 1,
                (true, _) => 0,
                (false, Some(at)) if at > 0 => at - 1,
                (false, _) => last,
            };
            if let Some(next) = open.get(next) {
                search.marked = Some(rows.rows[*next].id.clone());
                tx.scroll_into_view_in(format!("{}-rows", rows.key), rows.key_of(*next));
            }
            true
        }
    }
}

/// The key of what hands the keyboard on at the end of an open list. Nobody sees or hears it.
pub const AFTER_ALL: &str = "after-all";

/// Comes after all that Tab reaches in the list, and hands the keyboard on: what comes after the list in
/// the window is somewhere else. Where the button that had the keyboard is gone, as with its row, Rune
/// gives it to the next that can have it, which may be this: then it goes back to `field`.
fn after_all<A: 'static>(button: &str, field: String, reach: &Reach<A>, close: &Act<A>) -> El {
    let (button, reach, close) = (button.to_owned(), Rc::clone(reach), Rc::clone(close));
    el().key(AFTER_ALL)
        .size(1.0, 1.0)
        .mt(-1.0)
        .a11y_hidden()
        .focusable(true)
        .focus_ring(0.0, 0.0, Color::TRANSPARENT)
        .on_focus_change(move |app: &mut A, focused, tx: &mut Tx| {
            if focused && reach(app).tabbed {
                close(app, tx);
                goes_on(&KeyEvent::from(Key::Tab), &button, tx);
            } else if focused {
                tx.focus(field.clone(), false);
            }
        })
}

/// `change` on what in `field` takes the keys.
pub(crate) fn typed_into(field: El, change: &impl Fn(El) -> El) -> El {
    if field.cold.input.is_some() {
        return change(field);
    }
    let mut field = field;
    let inside = std::mem::take(&mut field.children);
    let inside = inside.into_iter().map(|one| typed_into(one, change));
    field.children = inside.collect();
    field
}

fn is_tab(event: &KeyEvent) -> bool {
    let mods = event.mods;
    event.key == Key::Tab && !(mods.cmd || mods.ctrl || mods.alt || mods.logo)
}

/// Return with Shift alone.
fn is_more(event: &KeyEvent) -> bool {
    let mods = event.mods;
    event.key == Key::Enter && mods.shift && !(mods.cmd || mods.ctrl || mods.alt || mods.logo)
}

fn is_plain(event: &KeyEvent) -> bool {
    let mods = event.mods;
    !(mods.cmd || mods.ctrl || mods.alt || mods.logo || mods.shift)
}

/// The room a field of the kit has before its words, where the kit says nothing else.
pub(crate) const KIT_PAD: f32 = 8.0;

/// The sign of the field.
pub(crate) static SIGN: Icon = Icon {
    name: "parts-searched-sign",
    view: 16.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"><circle cx="7" cy="7" r="4.25"/><path d="M10.25 10.25L13.5 13.5"/></g>"#,
};
