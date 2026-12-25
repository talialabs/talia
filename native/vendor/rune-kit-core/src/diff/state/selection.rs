//! Line selection, drag tracking, and the side used to copy selected text.

use super::{DiffLine, DiffMode, DiffState, LineRange, LineRef, Row, Side};
use crate::line_selection::{Column, LineEvent, LineSelection};

impl DiffState {
    pub fn selection(&self) -> Option<LineRange> {
        self.lines.selected().map(LineRange::from)
    }

    /// Select `sel`, ending any press on the line numbers.
    pub fn set_selection(&mut self, sel: Option<LineRange>) {
        let _ = self.lines.step(LineEvent::Set(sel.map(LineRange::lines)), |_| None);
    }

    /// The text of the lines shown as selected, one per line, without numbers or markers: what
    /// copying the selection gives. Where both sides are, a change gives what it removed and then
    /// what it added, as the stacked view shows them; an unchanged line comes once.
    pub fn selected_text(&self) -> Option<String> {
        let sel = self.selection()?;
        let (a, b) = self.selected_rows(&sel)?;
        let split = self.mode == DiffMode::Split;
        let shown = |side: Side| !split || side == sel.start.side || side == sel.end.side;
        let text = |side: Side, n: u32| self.side_line(sel.file, side, n).unwrap_or_default();
        let mut out = Vec::new();
        // Side by side, the added lines of a change wait until its removed ones are through.
        let mut added = Vec::new();
        for r in a..=b {
            let Some(&row) = self.rows.get(r as usize) else { continue };
            let (old, new) = (self.row_line(row, Side::Old), self.row_line(row, Side::New));
            if let (Some(old), Some(new)) = (old, new)
                && !matches!(row, Row::Pair { .. })
            {
                out.append(&mut added);
                let side = sel.start.side;
                out.push(text(side, if side == Side::Old { old } else { new }));
                continue;
            }
            if !split && old.is_some() {
                out.append(&mut added);
            }
            out.extend(old.filter(|_| shown(Side::Old)).map(|n| text(Side::Old, n)));
            added.extend(new.filter(|_| shown(Side::New)).map(|n| text(Side::New, n)));
        }
        out.append(&mut added);
        Some(out.join("\n"))
    }

    /// The selection's first and last rows.
    fn selected_rows(&self, sel: &LineRange) -> Option<(u32, u32)> {
        let a = self.row_of_line(sel.file, sel.start.side, sel.start.line)? as u32;
        let b = self.row_of_line(sel.file, sel.end.side, sel.end.line)? as u32;
        Some((a.min(b), a.max(b)))
    }

    /// Whether line `at` is in `sel`.
    pub(crate) fn contains(&self, sel: &LineRange, at: LineRef) -> bool {
        let Some((a, b)) = self.selected_rows(sel) else { return false };
        self.row_of_line(sel.file, at.side, at.line).is_some_and(|r| (a..=b).contains(&(r as u32)))
    }

    /// Whether row `r`'s line on `side` is selected.
    pub(crate) fn row_selected(&self, r: usize, side: Option<Side>) -> bool {
        let Some(sel) = self.selection() else { return false };
        let Some((a, b)) = self.selected_rows(&sel) else { return false };
        let Some(&row) = self.rows.get(r) else { return false };
        if !(a as usize..=b as usize).contains(&r) || row.file() != sel.file {
            return false;
        }
        side.is_none_or(|s| s == sel.start.side || s == sel.end.side)
    }

    /// A press on line `at`'s number: a new selection, or with `shift` one extended to it.
    /// Pressing the one selected line clears it on release, unless the press drags.
    pub(crate) fn press_line(&mut self, file: usize, at: LineRef, shift: bool) {
        self.cursor_before_drag = self.cursor;
        let point = DiffLine { file, at };
        let event = LineEvent::Press { at: point, column: Column::Numbers, shift };
        let mut lines = std::mem::take(&mut self.lines);
        let _ = lines.step(event, |p| self.row_of_line(p.file, p.at.side, p.at.line).map(|r| r as u32));
        self.lines = lines;
        if self.cursor_valid(point) {
            self.cursor = Some(point);
            self.cursor_side = at.side;
        }
    }
    /// The pointer, dragging from a line number, reached line `at`.
    pub(crate) fn drag_to(&mut self, file: usize, at: LineRef) {
        let point = DiffLine { file, at };
        let _ = self.lines.step(LineEvent::Move { at: point }, |_| None);
        if self.lines.tracking() && self.cursor_valid(point) {
            self.cursor = Some(point);
            self.cursor_side = at.side;
        }
    }

    /// The press on the line numbers ended: the selection it leaves.
    pub(crate) fn release_line(&mut self) -> Option<LineRange> {
        self.cursor_before_drag = None;
        let _ = self.lines.step(LineEvent::Release, |_| None);
        self.selection()
    }

    pub(crate) fn cancel_line(&mut self) {
        self.cursor = self.cursor_before_drag.take();
        if let Some(c) = self.cursor {
            self.cursor_side = c.at.side;
        }
        let _ = self.lines.step(LineEvent::Cancel, |_| None);
    }
    pub(crate) fn unselecting(&self) -> Option<LineRange> {
        if let LineSelection::Unselecting { line } = self.lines { Some(LineRange::from(line)) } else { None }
    }
    pub(crate) fn tap_code_line(&mut self, file: usize, at: LineRef) {
        let p = DiffLine { file, at };
        let _ = self.lines.step(LineEvent::Press { at: p, column: Column::Text, shift: false }, |_| None);
        let _ = self.lines.step(LineEvent::Release, |_| None);
        if self.cursor_valid(p) {
            (self.cursor, self.cursor_side) = (Some(p), at.side);
        }
    }

    pub(crate) fn copy_side(&self) -> Side {
        self.copy.side()
    }

    /// The pointer entered or left a line's text on `side`: text selection then copies that
    /// side. A held press keeps the cell it started in entered, so dragging across to the
    /// other side doesn't switch.
    /// Notes the pointer entering or leaving a line's code; returns whether that changed the
    /// side a selection copies, the only part the view reads.
    pub(crate) fn hover_text(&mut self, side: Side, cell: &str, inside: bool) -> bool {
        self.copy.step(side, cell, inside)
    }
}
