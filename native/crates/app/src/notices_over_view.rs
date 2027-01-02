//! What the pill over the message field says of a notice: its line with its buttons, and in the
//! opened pill all of its words (refurnish's `NoticeFace`). Which one stands in front is decided in
//! [`crate::app::pill_notices`].

use rune::{Color, El, Icon, col, el, icon, row, text};

use crate::app::pill_notices::Over;
use crate::app::{App, Main};
use crate::look::{Look, TINY, TINY_MEDIUM};
use crate::{
    banners_view, clone_banner, failed, handoff_view, limits_panel_view, offline_view, sign_in_view,
};

/// In a narrower field than this what a notice says stands under its title. The web app hides it
/// there (`@max-[400px]:sr-only`) and shows it behind a button.
const ONE_LINE: f32 = 400.0;

/// In a field as wide as this two buttons and the arrow have room beside each other.
const TWO_BESIDE: f32 = 260.0;

/// One notice, wherever in the pill it stands.
pub(crate) struct Said {
    pub key: &'static str,
    pub sign: &'static Icon,
    pub ink: Color,
    pub title: String,
    /// What it says beside its title, all of it.
    pub more: Option<String>,
    /// More than words, in the opened pill.
    pub body: Option<El>,
    /// What can be done about it.
    pub ends: Vec<El>,
    /// It is told at once.
    pub alert: bool,
    /// `more` is for the closed pill alone: the body says it whole.
    pub brief: bool,
}

impl Said {
    /// Whether its line leaves something out.
    pub(crate) fn has_more(&self) -> bool {
        self.more.is_some() || self.body.is_some()
    }

    /// What stands beside the body where there is room for all of it.
    fn more_whole(&self) -> Option<&String> {
        self.more.as_ref().filter(|_| !self.brief)
    }

    fn words(&self) -> String {
        match &self.more {
            Some(more) => format!("{}. {more}", self.title),
            None => self.title.clone(),
        }
    }

    /// It is read out by [`Said::told`], so that it is not said again when it changes its place.
    fn named(&self, part: El) -> El {
        part.key(self.key).role("group").label(self.words())
    }

    /// What a screen reader says of it when it comes, wherever in the pill it stands and whether
    /// that is open: nothing of it is seen (refurnish's `ComposerNoticeAnnouncements`).
    pub(crate) fn told(&self) -> El {
        el().key(format!("{}-told", self.key))
            .role(if self.alert { "alert" } else { "status" })
            .label(self.words())
            .absolute(0.0, 0.0)
            .size(1.0, 1.0)
    }

    /// Its line in the closed pill, or under what is `open` above it. `room`: how wide the message
    /// field is. `tail`: what stands behind its buttons, and never alone on a line.
    pub(crate) fn line(&mut self, look: &Look, open: bool, room: f32, tail: Vec<El>) -> El {
        let more = self.more.as_ref().filter(|_| !open).map(|more| {
            text(more.as_str())
                .font(TINY)
                .color(look.muted)
                .min_w(0.0)
                .max_w(220.0)
                .truncate()
                .help(more.as_str())
        });
        let title = text(self.title.as_str())
            .font(TINY_MEDIUM)
            .color(look.text)
            .min_w(0.0)
            .truncate()
            .help(self.title.as_str());
        let words = row()
            .gap(8.0)
            .items_center()
            .shrink()
            .child(icon(self.sign, 14.0).color(self.ink).shrink_by(0.0));
        // Not a line that wraps by itself: Rune takes one inside another for as high as one line.
        let words = if room < ONE_LINE {
            words.child(col().shrink().child(title).children(more))
        } else {
            words.child(title).children(more)
        };
        // One that is wider than all of the pane shortens its own words.
        let ends = std::mem::take(&mut self.ends).into_iter().map(El::shrink);
        let mut ends: Vec<El> = ends.collect();
        // Together they go under the words. In a narrow pane there is no room for all: there the last
        // two stay together, so that the last does not go to a line of its own, and in the narrowest
        // only that one keeps the tail.
        let kept = if room < TWO_BESIDE {
            ends.len().saturating_sub(1)
        } else if room < ONE_LINE {
            ends.len().saturating_sub(2)
        } else {
            0
        };
        let last: Vec<El> = ends.drain(kept..).chain(tail).collect();
        let last = (!last.is_empty()).then(|| {
            row()
                .key("pill-ends")
                .min_w(0.0)
                .max_w_full()
                .shrink()
                .gap(4.0)
                .items_center()
                .children(last)
        });
        self.named(
            row()
                .pl(15.0)
                .pr(4.0)
                .py(4.0)
                .gap(4.0)
                .items_center()
                .min_w(0.0)
                // In a narrow pane the buttons go under the words.
                .flex_wrap(),
        )
        .child(words)
        .children(ends)
        .children(last)
    }

    /// All its words, above its line.
    pub(crate) fn whole(&mut self, look: &Look) -> Option<El> {
        let body = self.body.take();
        let more = self.more_whole().map(|more| words(look, more));
        (more.is_some() || body.is_some()).then(|| {
            col()
                .key(format!("{}-whole", self.key))
                .px(14.0)
                .py(8.0)
                .gap(6.0)
                .children(more)
                .children(body)
        })
    }

    /// One that does not stand in front: all of it.
    pub(crate) fn below(mut self, look: &Look, room: f32) -> El {
        let mut ends = std::mem::take(&mut self.ends);
        // Here too the last does not go to a line of its own, where two have room.
        if room >= TWO_BESIDE && ends.len() > 2 {
            let last_two = ends.split_off(ends.len() - 2);
            let last = row().key("last-ends").gap(4.0).items_center();
            ends.push(last.children(last_two));
        }
        let title = row()
            .gap(8.0)
            .items_center()
            .child(icon(self.sign, 14.0).color(self.ink).shrink_by(0.0))
            .child(
                text(self.title.as_str())
                    .font(TINY_MEDIUM)
                    .color(look.text)
                    .wrap()
                    .grow(1.0)
                    .min_w(0.0),
            );
        let more = self.more_whole().map(|more| words(look, more));
        let body = self.body.take();
        self.named(col().pl(14.0).pr(8.0).py(8.0).gap(4.0))
            .child(title)
            .children(more)
            .children(body)
            // By its key it stays the same one when words come above it.
            .children((!ends.is_empty()).then(|| {
                row()
                    .key("ends")
                    .gap(4.0)
                    .items_center()
                    .justify_end()
                    .flex_wrap()
                    .children(ends)
            }))
    }
}

pub(crate) fn words(look: &Look, words: &str) -> El {
    text(words)
        .font(TINY)
        .color(look.muted)
        .wrap_anywhere()
        .selectable(true)
}

pub(crate) fn said(app: &App, look: &Look, main: &Main, over: Over) -> Option<Said> {
    match over {
        Over::Accounts => limits_panel_view::view(app, look, main),
        Over::Limit => banners_view::limit(look, main, app.now),
        Over::Away => offline_view::banner(look, main),
        Over::Failed => failed::strip(look, main),
        Over::Clone => clone_banner::view(look, main),
        Over::Move => handoff_view::banner(app, look, main),
        Over::Provider => sign_in_view::notice(look, main),
        Over::Branch | Over::Switch => banners_view::branch(look, main),
        Over::Stop => banners_view::stop(look, main),
        Over::Fresh => banners_view::fresh(look, main),
        Over::Feedback => banners_view::feedback(look, main),
    }
}
