//! The style panel of a marking: the looks of the selected elements, changed on the live page
//! before they are sent, as upstream's panel does in its desktop window. Every change is sent to the
//! page's script, which keeps what was there, so that ending the picking puts the page back.

use rune::TextEdit;
use rune_kit::Hsv;
use serde_json::{Value, json};
use talia_native_client::browser_draw::CHANGES_MAX;
use talia_native_client::browser_draw::styles::{self, Field, Shown};

use crate::app::Main;
use crate::app::notices::Notice;

/// One place for each control, by `Field as usize`.
const FIELDS: usize = 15;
const ALL: [Field; FIELDS] = [
    Field::Font,
    Field::FontSize,
    Field::Weight,
    Field::LineHeight,
    Field::TextColor,
    Field::Background,
    Field::Opacity,
    Field::Radius,
    Field::BorderColor,
    Field::BorderWidth,
    Field::Width,
    Field::Height,
    Field::Padding,
    Field::Margin,
    Field::Gap,
];

/// The controls of the panel.
pub struct Panel {
    /// What each control says; a text field's words are also what is typed into it.
    fields: [TextEdit; FIELDS],
    /// What was last read from the page or set on it, so that leaving a field that was not typed
    /// into changes nothing.
    set: [String; FIELDS],
    /// Width by height as they were read.
    aspect: f64,
}

impl Panel {
    fn new(shown: &Shown) -> Self {
        let set = ALL.map(|field| shown.get(field).to_owned());
        Self {
            fields: std::array::from_fn(|at| TextEdit::new(&set[at])),
            set,
            aspect: shown.aspect,
        }
    }

    #[must_use]
    pub fn edit(&self, field: Field) -> &TextEdit {
        &self.fields[field as usize]
    }

    #[must_use]
    pub fn says(&self, field: Field) -> &str {
        &self.fields[field as usize].text
    }

    fn write(&mut self, field: Field, value: &str) {
        self.fields[field as usize] = TextEdit::new(value);
        value.clone_into(&mut self.set[field as usize]);
    }
}

pub struct State {
    /// Whether the panel is unfolded.
    open: bool,
    /// The selected elements, as last told.
    ids: Vec<String>,
    /// The looks of the first of them, as last told.
    looks: Value,
    panel: Option<Panel>,
    /// Whether width and height keep their ratio.
    locked: bool,
    /// The colour each swatch shows, the one its field names and the page has. Upstream's stay
    /// black until a colour is picked or typed.
    swatches: [Hsv; 3],
    /// How opaque each is; none where the page's words for it cannot be read here.
    alphas: [Option<f64>; 3],
    /// Which colours were set here since the fields were read.
    edited: [bool; 3],
    /// How many changes the page has noted.
    changes: u64,
    /// The colour whose picker is open.
    picker: Option<Field>,
    /// What the colour was before the picker was taken hold of.
    before: Option<Before>,
    /// The choice whose list is open: the font or the weight.
    list: Option<Field>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            open: false,
            ids: Vec::new(),
            looks: Value::Null,
            panel: None,
            locked: true,
            swatches: [Hsv::new(0.0, 0.0, 0.0); 3],
            alphas: [None; 3],
            edited: [false; 3],
            changes: 0,
            picker: None,
            before: None,
            list: None,
        }
    }
}

/// A colour control as it was: its words, swatch and opacity, and whether it had been set.
struct Before {
    words: String,
    swatch: Hsv,
    alpha: Option<f64>,
    edited: bool,
}

/// The colour controls and their CSS properties, by the place of their swatch.
const COLOURS: [(Field, &str); 3] = [
    (Field::TextColor, "color"),
    (Field::Background, "background-color"),
    (Field::BorderColor, "border-color"),
];

impl State {
    /// The swatch shows `colour`. A grey has no hue of its own: the one there stays.
    fn paint(&mut self, at: usize, ([red, green, blue], alpha): ([u8; 3], f64)) {
        let colour = Hsv::from_srgb8([red, green, blue]);
        if colour.hex() != self.swatches[at].hex() {
            self.swatches[at] = colour.keep_hue(self.swatches[at]);
        }
        self.alphas[at] = Some(alpha);
    }

    /// The swatches take the page's colours, which may also have moved without their being set (a
    /// border's colour follows the text's), and so do the fields that nothing was typed into. An
    /// open picker is left alone: what the page says may be behind what is being dragged.
    fn follow_page(&mut self) {
        for (at, (field, property)) in COLOURS.into_iter().enumerate() {
            if self.picker == Some(field) {
                continue;
            }
            let Some(words) = self.looks[property].as_str().map(str::to_owned) else {
                continue;
            };
            let page = styles::colour(&words);
            match page {
                Some(colour) => self.paint(at, colour),
                None => self.alphas[at] = None,
            }
            if let Some(panel) = &mut self.panel
                && !self.edited[at]
                && page.is_some()
                && panel.says(field) == panel.set[field as usize]
                && styles::colour(panel.says(field)) != page
            {
                panel.write(field, &words);
            }
        }
    }
}

/// Which swatch a colour control has.
fn swatch(field: Field) -> Option<usize> {
    match field {
        Field::TextColor => Some(0),
        Field::Background => Some(1),
        Field::BorderColor => Some(2),
        _ => None,
    }
}

impl Main {
    /// A new picking begins: the panel is folded and knows nothing.
    pub(super) fn style_begins(&mut self) {
        self.browser_style = State::default();
    }

    /// The page told what is selected. The controls are read again only where an element was added,
    /// as upstream's are, so that a change being typed is not written over by its own echo.
    pub(super) fn style_selection(&mut self, message: &Value) {
        let state = &mut self.browser_style;
        let told = message["elements"].as_array().into_iter().flatten();
        let ids: Vec<String> = told
            .filter_map(|one| one["id"].as_str().map(str::to_owned))
            .collect();
        let added = ids.iter().any(|id| !state.ids.contains(id));
        state.ids = ids;
        state.looks = message["styles"].clone();
        state.changes = message["changes"].as_u64().unwrap_or(0);
        if state.ids.is_empty() {
            state.panel = None;
            state.picker = None;
            state.list = None;
        } else if state.open && (added || state.panel.is_none()) {
            self.read_styles();
        } else {
            state.follow_page();
        }
    }

    fn read_styles(&mut self) {
        let state = &mut self.browser_style;
        state.panel = styles::shown(&state.looks).map(|shown| Panel::new(&shown));
        state.edited = [false; 3];
        // A picker that is open is another element's.
        state.picker = None;
        state.before = None;
        state.follow_page();
    }

    /// The button that unfolds the panel, and folds it.
    pub fn toggle_style_panel(&mut self) {
        self.browser_style.open = !self.browser_style.open;
        self.browser_style.picker = None;
        self.browser_style.list = None;
        if self.browser_style.open && !self.browser_style.ids.is_empty() {
            self.read_styles();
        }
    }

    #[must_use]
    pub fn style_panel_open(&self) -> bool {
        self.browser_style.open
    }

    /// The controls, where the panel is unfolded and an element is selected.
    #[must_use]
    pub fn style_panel(&self) -> Option<&Panel> {
        let state = &self.browser_style;
        (state.open && !state.ids.is_empty())
            .then_some(state.panel.as_ref())
            .flatten()
    }

    #[must_use]
    pub fn style_ratio_locked(&self) -> bool {
        self.browser_style.locked
    }

    pub fn toggle_style_ratio(&mut self) {
        self.browser_style.locked = !self.browser_style.locked;
    }

    /// The field that typing goes into.
    pub fn style_field_mut(&mut self, field: Field) -> Option<&mut TextEdit> {
        let panel = self.browser_style.panel.as_mut()?;
        Some(&mut panel.fields[field as usize])
    }

    /// Sends what a control that now says `value` does. Nothing while the marking is on its way to
    /// the message, which holds the changes as they were when it was asked for.
    pub fn set_style(&mut self, field: Field, value: &str) {
        if !self.picking_element() || self.mark_going() {
            return;
        }
        if !(self.page.live.as_ref()).is_some_and(|live| live.connected) {
            self.notify(Notice::error("The page is not connected. Try again."));
            return;
        }
        let locked = self.browser_style.locked;
        let Some(panel) = &mut self.browser_style.panel else {
            return;
        };
        panel.set[field as usize] = value.to_owned();
        if panel.says(field) != value {
            panel.fields[field as usize] = TextEdit::new(value);
        }
        let made = styles::sets(field, value, locked.then_some(panel.aspect));
        if let Some((other, words)) = &made.other {
            panel.write(*other, words);
        }
        // A colour in numbers shows on the swatch at once; what other words come to, the page says.
        if let Some(at) = swatch(field) {
            self.browser_style.edited[at] = true;
            if let Some(colour) = styles::colour(value) {
                self.browser_style.paint(at, colour);
            }
        }
        for (property, value) in made.properties {
            self.send_browser(&json!({
                "type": "pick", "op": "style", "property": property, "value": value,
            }));
        }
    }

    /// Sets what was typed into a field, where something was.
    pub fn set_typed_style(&mut self, field: Field) {
        let Some(panel) = &self.browser_style.panel else {
            return;
        };
        let typed = panel.says(field).to_owned();
        if typed == panel.set[field as usize] {
            return;
        }
        // The words stay as typed: only what they do is taken from them.
        self.set_style(field, &typed);
    }

    #[must_use]
    pub fn style_swatch(&self, field: Field) -> Hsv {
        swatch(field).map_or(Hsv::new(0.0, 0.0, 0.0), |at| {
            self.browser_style.swatches[at]
        })
    }

    #[must_use]
    pub fn style_picker(&self) -> Option<Field> {
        self.browser_style.picker
    }

    /// How opaque a colour is; none where it cannot be told here.
    #[must_use]
    pub fn style_alpha(&self, field: Field) -> Option<f64> {
        swatch(field).and_then(|at| self.browser_style.alphas[at])
    }

    /// Whether there are more changes than go with a message.
    #[must_use]
    pub fn too_many_style_changes(&self) -> bool {
        self.browser_style.changes > CHANGES_MAX as u64
    }

    #[must_use]
    pub fn style_list(&self) -> Option<Field> {
        self.browser_style.list
    }

    /// The button of a choice was pressed.
    pub fn toggle_style_list(&mut self, field: Field) {
        let open = self.browser_style.list == Some(field);
        self.browser_style.list = (!open).then_some(field);
    }

    pub fn close_style_list(&mut self) {
        self.browser_style.list = None;
    }

    /// The swatch of a colour was pressed.
    pub fn toggle_style_picker(&mut self, field: Field) {
        let open = self.browser_style.picker == Some(field);
        self.browser_style.picker = (!open).then_some(field);
        self.browser_style.before = None;
        self.browser_style.follow_page();
    }

    /// The picker moved to a colour.
    pub fn pick_style_colour(&mut self, field: Field, colour: Hsv) {
        let Some(at) = swatch(field) else {
            return;
        };
        let state = &mut self.browser_style;
        if state.before.is_none() {
            state.before = state.panel.as_ref().map(|panel| Before {
                words: panel.says(field).to_owned(),
                swatch: state.swatches[at],
                alpha: state.alphas[at],
                edited: state.edited[at],
            });
        }
        self.browser_style.swatches[at] = colour;
        self.browser_style.alphas[at] = Some(1.0);
        let words = colour.hex();
        if (self.browser_style.panel.as_ref()).is_some_and(|panel| panel.says(field) != words) {
            self.set_style(field, &words);
        }
    }

    /// The picker was let go of: what it came to stays.
    pub fn keep_style_colour(&mut self) {
        self.browser_style.before = None;
    }

    /// A drag of the picker was given up. The picker knows the colour only as red, green and
    /// blue, so that none at all would come back as black: the words from before are set again.
    pub fn cancel_style_colour(&mut self, field: Field) {
        let (Some(at), Some(before)) = (swatch(field), self.browser_style.before.take()) else {
            return;
        };
        self.set_style(field, &before.words);
        let state = &mut self.browser_style;
        state.swatches[at] = before.swatch;
        state.alphas[at] = before.alpha;
        state.edited[at] = before.edited;
    }

    /// The arrows of a number field: one up or down, inside the field's range.
    pub fn step_style(&mut self, field: Field, by: f64) {
        let (low, high) = match field {
            Field::FontSize => (1.0, 300.0),
            Field::Radius => (0.0, 300.0),
            Field::BorderWidth => (0.0, 100.0),
            Field::Width | Field::Height => (f64::MIN, f64::MAX),
            _ => return,
        };
        let Some(panel) = &self.browser_style.panel else {
            return;
        };
        let value = panel.says(field).parse::<f64>().ok();
        let value = value.filter(|one| one.is_finite()).unwrap_or(0.0);
        self.set_style(field, &(value + by).clamp(low, high).to_string());
    }
}
