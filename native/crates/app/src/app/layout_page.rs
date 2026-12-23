//! Settings › Layout: keeps what is chosen there, and what it makes the side pane open.

use talia_native_client::layout_prefs::{self, LayoutPrefs, OpensOn};
use talia_native_client::layout_template::{
    self, Drop, PaneKind, Path, Side, Span, Template, slots,
};
use talia_native_client::tabs::Direction;

use super::Main;
use super::right::Surface;

/// Edits of the picture that Undo takes back, per visit of the page.
const UNDO_LIMIT: usize = 20;

/// How high the picture is, and the room around the panes in it.
pub const CANVAS_HEIGHT: f32 = 262.0;
pub const CANVAS_PADDING: f32 = 10.0;

/// A kind of pane hanging on the pointer: where the pointer is in the window, and where the pane
/// would land if let go.
#[derive(Clone, Copy, Debug)]
pub struct Chip {
    pub kind: PaneKind,
    pub point: [f32; 2],
    pub drop: Option<Drop>,
}

/// What "Your layout" holds while the page is open.
#[derive(Default)]
pub struct Editor {
    undo: Vec<Template>,
    /// The pane whose menu is open.
    pub(crate) selected: Option<Path>,
    /// A line being dragged: which of [`slots`]'s, and the picture it would leave.
    pub(crate) divider: Option<(usize, Template)>,
    /// What the size slider holds before it is let go.
    pub(crate) size: Option<f64>,
    pub(crate) chip: Option<Chip>,
    /// Where the picture was last drawn, in the window.
    pub(crate) canvas: [f32; 4],
}

impl Editor {
    #[must_use]
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    /// The picture without the room around the panes, in points.
    #[must_use]
    pub(crate) fn inner(&self) -> (f64, f64) {
        let around = 2.0 * CANVAS_PADDING;
        // Before the first layout: the page at its full width.
        let width = if self.canvas[2] > 0.0 {
            self.canvas[2]
        } else {
            606.0
        };
        (
            f64::from(width - around),
            f64::from(CANVAS_HEIGHT - around),
        )
    }
}

impl Main {
    #[must_use]
    pub fn layout_prefs(&self) -> LayoutPrefs {
        LayoutPrefs::of(self.device())
    }

    /// Keeps a change of the page. Another picture or placement forgets the sizes that were
    /// dragged under the old one.
    pub fn change_layout(&mut self, change: impl FnOnce(&mut LayoutPrefs)) {
        let before = self.layout_prefs();
        let mut after = before.clone();
        change(&mut after);
        if after == before {
            return;
        }
        self.keep_preference(layout_prefs::KEY, after.to_value());
        if after.template != before.template
            || after.terminal_placement != before.terminal_placement
            || after.side_pane_placement != before.side_pane_placement
        {
            self.forget_companion_shares();
        }
    }

    /// What the side pane shows first where the thread has had nothing there: what
    /// "Side pane opens on" says, where the thread has it, else a new tab
    /// (`openSidePaneDefault`).
    pub(crate) fn open_side_pane(&mut self) {
        let on = self.layout_prefs().side_pane_opens_on;
        let last = on == OpensOn::LastUsed;
        if (last || on == OpensOn::Diff) && self.own_changes().is_some() {
            self.open_diff();
        } else if (last || on == OpensOn::Files) && self.project_folder().is_some() {
            self.open_surface(Surface::Files);
        } else if on == OpensOn::Browser && self.browser_supported() {
            self.new_browser_tab(None);
        } else if on == OpensOn::PullRequest && self.thread_pull().is_some() {
            self.open_pull();
        } else {
            self.open_launcher_beside();
        }
    }
}

/// "Your layout": the picture and what changes it.
impl Main {
    /// The picture as drawn: with what a line or the size slider being dragged would leave.
    #[must_use]
    pub(crate) fn shown_template(&self) -> Template {
        let editor = &self.layout_editor;
        if let Some((_, preview)) = &editor.divider {
            return preview.clone();
        }
        let kept = self.layout_prefs().template;
        match editor.selected.zip(editor.size) {
            Some((path, size)) => kept.with_share(path, size),
            None => kept,
        }
    }

    /// One call per finished edit of the picture.
    pub fn edit_template(&mut self, next: Template) {
        let current = self.layout_prefs().template;
        if next == current {
            return;
        }
        let undo = &mut self.layout_editor.undo;
        undo.push(current);
        let over = undo.len().saturating_sub(UNDO_LIMIT);
        undo.drain(..over);
        self.change_layout(|prefs| prefs.template = next);
    }

    pub fn undo_template(&mut self) {
        if let Some(previous) = self.layout_editor.undo.pop() {
            self.layout_editor.selected = None;
            self.change_layout(|prefs| prefs.template = previous);
        }
    }

    pub fn reset_template(&mut self) {
        self.layout_editor.selected = None;
        self.edit_template(Template::default());
    }

    /// Opens the menu of a pane, or closes it.
    pub fn choose_template_pane(&mut self, path: Option<Path>) {
        let editor = &mut self.layout_editor;
        editor.selected = path.filter(|path| editor.selected != Some(*path));
        editor.size = None;
    }

    pub fn set_pane_kind(&mut self, kind: PaneKind) {
        if let Some(path) = self.layout_editor.selected {
            let next = self.layout_prefs().template.with_kind(path, kind);
            self.edit_template(next);
        }
    }

    pub fn set_pane_span(&mut self, span: Span) {
        if let Some(path) = self.layout_editor.selected {
            let next = self.layout_prefs().template.with_span(path, span);
            self.edit_template(next);
        }
    }

    /// The size slider: shown while it moves, kept when it is let go.
    pub fn set_pane_size(&mut self, share: f64, done: bool) {
        self.layout_editor.size = (!done).then_some(share);
        if let Some(path) = self.layout_editor.selected.filter(|_| done) {
            let next = self.layout_prefs().template.with_share(path, share);
            self.edit_template(next);
        }
    }

    /// "Split right" and "Split down" of a pane's menu: two halves of the same kind.
    pub fn split_template_pane(&mut self, side: Direction) {
        let Some(path) = self.layout_editor.selected.take() else {
            return;
        };
        let template = self.layout_prefs().template;
        if let Some(pane) = template.pane(path) {
            self.edit_template(template.split(path, side, pane.kind, 0.5));
        }
    }

    /// "Remove pane": not the only one, and not the only chat.
    pub fn remove_template_pane(&mut self) {
        let template = self.layout_prefs().template;
        let Some(path) = self.layout_editor.selected else {
            return;
        };
        if template.count() > 1 && !template.is_only_chat(path) {
            self.layout_editor.selected = None;
            self.edit_template(template.remove(path));
        }
    }

    /// A line of the picture dragged by `travel` points from where it was pressed.
    pub fn drag_divider(&mut self, at: usize, travel: f32) {
        let template = self.layout_prefs().template;
        let Some(line) = slots(&template).1.get(at).copied() else {
            return;
        };
        let (width, height) = self.layout_editor.inner();
        let extent = match line.column {
            Some(_) => line.pair.height * height,
            None => line.pair.width * width,
        };
        let raw = (line.share + f64::from(travel) / extent).clamp(0.0, 1.0);
        let share = layout_template::snapped(raw, extent);
        let next = resized(&template, line.column, line.index, share);
        self.layout_editor.selected = None;
        self.layout_editor.divider = Some((at, next));
    }

    /// The line is let go: what it showed is kept, unless the drag was given up.
    pub fn end_divider(&mut self, keep: bool) {
        if let Some((_, next)) = self.layout_editor.divider.take()
            && keep
        {
            self.edit_template(next);
        }
    }

    /// An arrow key on a line.
    pub fn nudge_divider(&mut self, at: usize, step: f64) {
        let template = self.layout_prefs().template;
        if let Some(line) = slots(&template).1.get(at).copied() {
            let share = line.share + step;
            self.edit_template(resized(&template, line.column, line.index, share));
        }
    }

    /// A chip is carried to this point of the window.
    pub fn carry_pane_kind(&mut self, kind: PaneKind, point: [f32; 2]) {
        let [left, top, ..] = self.layout_editor.canvas;
        let at = (
            f64::from(point[0] - left - CANVAS_PADDING),
            f64::from(point[1] - top - CANVAS_PADDING),
        );
        let size = self.layout_editor.inner();
        let drop = layout_template::drop_at(&self.layout_prefs().template, at, size);
        self.layout_editor.selected = None;
        self.layout_editor.chip = Some(Chip { kind, point, drop });
    }

    /// The chip is let go: the pane goes where the picture showed, unless the drag was given up.
    pub fn drop_pane_kind(&mut self, keep: bool) {
        if let Some(chip) = self.layout_editor.chip.take()
            && let Some(drop) = chip.drop.filter(|_| keep)
        {
            let next = self.layout_prefs().template.dropped(drop, chip.kind);
            self.edit_template(next);
        }
    }

    /// A press on a chip: the pane joins on the right.
    pub fn add_template_pane(&mut self, kind: PaneKind) {
        let next = self.layout_prefs().template.extend(Side::Right, kind);
        self.edit_template(next);
    }
}

fn resized(template: &Template, column: Option<usize>, index: usize, share: f64) -> Template {
    match column {
        Some(column) => template.resize_pane_divider(column, index, share),
        None => template.resize_column_divider(index, share),
    }
}
