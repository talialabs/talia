//! A slider (`<input type=range>`): its value and what the mouse and the keys make of it, as in
//! Chromium (`RangeInputType`, `StepRange`).

use blitz_traits::events::{BlitzInputEvent, DomEventData};
use blitz_traits::node_id::NodeId;
use blitz_traits::time::Timestamp;
use keyboard_types::{Key, NamedKey};
use markup5ever::local_name;
use stylo_taffy::CopyStyleGetters as _;
use style::computed_values::direction::T as Direction;

use super::{ElementData, SpecialElementData};
use crate::BaseDocument;

/// How wide and high the round thing is that one drags, in CSS pixels.
pub const RANGE_THUMB: f64 = 16.0;

/// What the attributes and the value of a slider say.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RangeInput {
    pub min: f64,
    /// Never below `min`
    pub max: f64,
    /// None for `step=any`
    step: Option<f64>,
    /// The values are `base` and whole steps from there.
    base: f64,
    /// How many digits after the point a value has at most
    decimals: usize,
    pub value: f64,
}

/// A number as attributes and scripts write it.
fn number(text: &str) -> Option<f64> {
    let is_written = text.starts_with(|c: char| c.is_ascii_digit() || c == '-' || c == '.');
    let number: f64 = is_written.then(|| text.parse().ok())??;
    number.is_finite().then_some(number)
}

fn decimals(text: &str) -> usize {
    let (digits, exponent) = text.split_once(['e', 'E']).unwrap_or((text, "0"));
    let after = digits.split_once('.').map_or(0, |(_, after)| after.len());
    let exponent: i64 = exponent.parse().unwrap_or(0);
    (after as i64 - exponent).clamp(0, 12) as usize
}

impl RangeInput {
    /// The nearest value it can have.
    fn fitted(&self, value: f64) -> f64 {
        let inside = value.min(self.max).max(self.min);
        let Some(step) = self.step else {
            return inside;
        };
        let mut rounded = self.base + ((inside - self.base) / step).round() * step;
        if rounded > self.max + step * 1e-9 {
            rounded -= step;
        } else if rounded < self.min - step * 1e-9 {
            rounded += step;
        }
        // A step may be longer than the whole slider.
        if rounded < self.min - step * 1e-9 || rounded > self.max + step * 1e-9 {
            return inside;
        }
        let digits = 10f64.powi(self.decimals as i32);
        (rounded * digits).round() / digits
    }

    /// How far along the slider the value is, from 0 to 1.
    pub fn ratio(&self) -> f64 {
        self.ratio_of(self.value)
    }

    /// The same for another value.
    pub fn ratio_of(&self, value: f64) -> f64 {
        if self.max > self.min {
            (value - self.min) / (self.max - self.min)
        } else {
            0.0
        }
    }

    /// The value as scripts and forms get it.
    pub fn text(&self) -> String {
        // No "-0"
        format!("{}", self.value + 0.0)
    }

    /// Whether this is one of its values.
    pub fn has(&self, value: f64) -> bool {
        self.fitted(value) == value
    }

    /// `is_rtl` says that the slider goes from the right to the left.
    fn after_key(&self, key: &Key, is_rtl: bool) -> Option<f64> {
        let whole = self.max - self.min;
        let step = self.step.unwrap_or(whole / 100.0);
        let long = (whole / 10.0).max(step);
        let value = match key {
            Key::Named(NamedKey::ArrowRight) if is_rtl => self.value - step,
            Key::Named(NamedKey::ArrowLeft) if is_rtl => self.value + step,
            Key::Named(NamedKey::ArrowUp | NamedKey::ArrowRight) => self.value + step,
            Key::Named(NamedKey::ArrowDown | NamedKey::ArrowLeft) => self.value - step,
            Key::Named(NamedKey::PageUp) => self.value + long,
            Key::Named(NamedKey::PageDown) => self.value - long,
            Key::Named(NamedKey::Home) => self.min,
            Key::Named(NamedKey::End) => self.max,
            _ => return None,
        };
        Some(self.fitted(value))
    }
}

impl ElementData {
    pub fn is_range_input(&self) -> bool {
        self.name.local == local_name!("input")
            && self
                .attr(local_name!("type"))
                .is_some_and(|kind| kind.eq_ignore_ascii_case("range"))
    }

    /// The slider this is, if it is one.
    pub fn range_input(&self) -> Option<RangeInput> {
        if !self.is_range_input() {
            return None;
        }
        let attr = |name| self.attr(name).filter(|text| number(text).is_some());
        let (min, max) = (attr(local_name!("min")), attr(local_name!("max")));
        let value = attr(local_name!("value"));
        let base = min.or(value).unwrap_or("0");
        let step = self.attr(local_name!("step")).unwrap_or("1");
        let is_free = step.eq_ignore_ascii_case("any");
        let step = match number(step) {
            Some(number) if number > 0.0 => step,
            _ => "1",
        };
        let low = min.and_then(number).unwrap_or(0.0);
        let mut range = RangeInput {
            min: low,
            max: max.and_then(number).unwrap_or(100.0).max(low),
            step: number(step).filter(|_| !is_free),
            base: number(base).unwrap_or(0.0),
            decimals: decimals(step).max(decimals(base)),
            value: 0.0,
        };
        let value = match self.special_data {
            SpecialElementData::RangeInput(value) => Some(value),
            _ => value.and_then(number),
        };
        range.value = range.fitted(value.unwrap_or((range.min + range.max) / 2.0));
        Some(range)
    }

    /// Gives the slider a value by its text, as a script does. Not a number: the middle.
    pub fn set_range_value(&mut self, text: &str) {
        if let Some(range) = self.range_input() {
            let value = number(text).unwrap_or((range.min + range.max) / 2.0);
            self.special_data = SpecialElementData::RangeInput(range.fitted(value));
        }
    }
}

impl BaseDocument {
    /// Gives a slider a value by its text, as a script does. Returns whether it is a slider.
    pub fn set_range_value(&mut self, node_id: NodeId, text: &str) -> bool {
        let node = self.get_node_mut(node_id);
        let element = node.and_then(|node| node.element_data_mut());
        let Some(element) = element.filter(|element| element.is_range_input()) else {
            return false;
        };
        element.set_range_value(text);
        self.has_changes = true;
        self.shell_provider.request_redraw();
        true
    }

    fn range_input(&self, node_id: NodeId) -> Option<RangeInput> {
        let element = self.get_node(node_id)?.element_data()?;
        let is_disabled = element.has_attr(local_name!("disabled"));
        element.range_input().filter(|_| !is_disabled)
    }

    /// Where the slider starts in the window, and how far its thumb goes from there.
    fn range_track(&self, node_id: NodeId) -> Option<(f64, f64)> {
        let rect = self.get_client_bounding_rect(node_id)?;
        let layout = self.get_node(node_id)?.final_layout();
        let left = f64::from(layout.border.left + layout.padding.left);
        let right = f64::from(layout.border.right + layout.padding.right);
        Some((rect.x + left, (rect.width - left - right - RANGE_THUMB).max(0.0)))
    }

    /// Whether the slider goes from the right to the left.
    fn is_range_rtl(&self, node_id: NodeId) -> bool {
        let style = self.get_node(node_id).and_then(|node| node.primary_styles());
        style.is_some_and(|style| style.clone_direction() == Direction::Rtl)
    }

    /// Moves the slider. Returns whether its value is another one now.
    fn move_range(&mut self, node_id: NodeId, value: f64, timestamp: Timestamp) -> bool {
        let Some(range) = self.range_input(node_id) else {
            return false;
        };
        let value = range.fitted(value);
        if value == range.value {
            return false;
        }
        let text = RangeInput { value, ..range }.text();
        let node = &mut self.nodes[node_id];
        if let Some(element) = node.element_data_mut() {
            element.special_data = SpecialElementData::RangeInput(value);
        }
        self.has_changes = true;
        self.shell_provider.request_redraw();
        let event = DomEventData::Input(BlitzInputEvent { value: text });
        self.queue_ua_event(node_id, event, timestamp);
        true
    }

    /// The left button goes down at this place of the window. Returns the value before that.
    pub(crate) fn press_range(&mut self, node_id: NodeId, x: f32, at: Timestamp) -> Option<f64> {
        let range = self.range_input(node_id)?;
        let (left, room) = self.range_track(node_id)?;
        let ratio = range.ratio();
        let along = if self.is_range_rtl(node_id) { 1.0 - ratio } else { ratio };
        let thumb = left + along * room;
        // The thumb itself is only taken hold of.
        if !(thumb..=thumb + RANGE_THUMB).contains(&f64::from(x)) {
            self.drag_range(node_id, x, at);
        }
        Some(range.value)
    }

    pub(crate) fn drag_range(&mut self, node_id: NodeId, x: f32, at: Timestamp) -> bool {
        let Some(range) = self.range_input(node_id) else {
            return false;
        };
        let Some((left, room)) = self.range_track(node_id).filter(|(_, room)| *room > 0.0) else {
            return false;
        };
        let along = ((f64::from(x) - left - RANGE_THUMB / 2.0) / room).clamp(0.0, 1.0);
        let ratio = if self.is_range_rtl(node_id) { 1.0 - along } else { along };
        self.move_range(node_id, range.min + ratio * (range.max - range.min), at)
    }

    /// The button is up again.
    pub(crate) fn release_range(&mut self, node_id: NodeId, before: f64, at: Timestamp) {
        self.shell_provider.request_redraw();
        let Some(range) = self.range_input(node_id) else {
            return;
        };
        if range.value != before {
            let event = DomEventData::Change(BlitzInputEvent { value: range.text() });
            self.queue_ua_event(node_id, event, at);
        }
    }

    /// Returns whether it is a key of the slider's.
    pub(crate) fn press_key_on_range(&mut self, node_id: NodeId, key: &Key, at: Timestamp) -> bool {
        let Some(range) = self.range_input(node_id) else {
            return false;
        };
        let Some(value) = range.after_key(key, self.is_range_rtl(node_id)) else {
            return false;
        };
        if self.move_range(node_id, value, at) {
            self.release_range(node_id, range.value, at);
        }
        true
    }

    /// Whether the mouse holds this slider.
    pub fn is_range_held(&self, node_id: NodeId) -> bool {
        matches!(self.drag_mode, crate::events::DragMode::Range { node, .. } if node == node_id)
    }

    /// Whether a slider has the keyboard.
    pub fn is_range_focused(&self) -> bool {
        self.focus_node_id
            .is_some_and(|node_id| self.range_input(node_id).is_some())
    }
}
