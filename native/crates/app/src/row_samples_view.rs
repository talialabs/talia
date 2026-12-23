//! The sample threads of the row layout's editor: the card as it is arranged, and rows in every
//! state under it (`SampleRow`, `Samples`). They are drawn as the list draws a row, and take no
//! press.

use std::sync::Arc;

use rune::{El, ScrollSpec, col, el, hex, icon, row, text};
use talia_native_client::glance::preview::{PROJECTS, STAGE, Sample, samples};
use talia_native_client::glance::{self, Mark};
use talia_native_client::row_layout::{Item, Layout};
use talia_native_client::settings::Machine;
use talia_native_client::time::{Millis, age};

use crate::app::glance::Marks;
use crate::app::{App, Main};
use crate::glance_view;
use crate::icons;
use crate::look::{BODY, Look, TINY, TITLE};
use crate::row_layout_view::{Pieces, thread_card};

/// The sign of one of the samples' projects: its letters on its colour.
fn monogram(look: &Look, project: usize) -> El {
    let (name, letters, _) = PROJECTS[project];
    let (light, dark) = if project == 0 {
        ("#2563eb", "#60a5fa")
    } else {
        ("#059669", "#34d399")
    };
    let color = hex(if look.kit.dark { dark } else { light }).unwrap_or(look.working);
    row()
        .key(format!("monogram-{name}"))
        .w(16.0)
        .h(16.0)
        .center()
        .radius(4.0)
        .fill(color.alpha(0.14))
        .child(text(letters).font(TINY.mono()).color(color))
}

/// What the samples are drawn with.
struct Ground<'a> {
    look: &'a Look,
    main: &'a Main,
    layout: &'a Layout,
    now: Millis,
    /// Some of them run on a second machine.
    several: bool,
}

impl Ground<'_> {
    /// One sample as a card; `stage` is the one being arranged, which shows as the open thread.
    fn card(&self, sample: &Sample, index: usize, stage: bool) -> El {
        let (look, layout) = (self.look, self.layout);
        let thread = sample.row(index, self.now);
        let server: Arc<str> = Arc::from("sample");
        let shown = glance::shown(&thread, None);
        let marks = Marks {
            pull: sample.pull_badge(),
            issues: sample.issue_badge(),
            terminals: sample.terminals,
        };
        let receded = !stage && shown.recedes;
        let (font, ink) = if receded {
            (BODY, look.title.alpha(0.75))
        } else {
            (TITLE, look.title)
        };
        let title = text(thread.title.as_str()).font(font).color(ink);
        let title = if layout.title_wraps() {
            title.wrap().max_lines(2)
        } else {
            title.truncate()
        };
        // A hidden time leaves only the status.
        let when = if layout.hides(Item::Time) {
            String::new()
        } else {
            age(thread.at, self.now)
        };
        let signs = glance_view::marks(look, (&server, &thread.id), &marks, sample.subagents);
        let (environment, machine) = if self.several && sample.remote {
            ("Studio Mac", Machine::Laptop)
        } else {
            let machine = self.main.server_config().machine();
            (self.main.environment.as_str(), machine)
        };
        let pin = thread.pinned.then(|| {
            el().key("pin")
                .role("img")
                .label("Pinned")
                .child(icon(&icons::PIN, 12.0).color(look.muted))
        });
        let pieces = Pieces {
            thread: &thread,
            environment,
            machine: glance_view::machine(look, machine),
            project_icon: monogram(look, sample.project),
            title,
            pen: None,
            pin,
            status: glance_view::corner(look, shown, &when, self.now),
            terminal: signs.terminal,
            subagents: signs.subagents,
            pull: signs.pull,
            issues: signs.issues,
            agent: icon(&icons::CLAUDE, 12.0).color(look.claude.alpha(0.6)),
            buttons: None,
        };
        let (lines, height) = thread_card(look, layout, &marks, pieces);
        let word = shown.mark.map_or("idle", Mark::spoken);
        let card = col()
            .key(thread.id.clone())
            .role("listitem")
            .label(format!("{}, {word}", thread.title))
            .min_h(height)
            .px(10.0)
            .py(8.0)
            .radius(8.0)
            .child(lines);
        if stage {
            card.fill(look.card).box_shadow(look.raised_shadow)
        } else {
            card
        }
    }
}

/// The card being arranged, and the samples that follow each change of it.
pub(crate) fn views(look: &Look, app: &App, main: &Main, layout: &Layout) -> [El; 2] {
    let ground = Ground {
        look,
        main,
        layout,
        now: app.now,
        several: main.row_samples_several(app.projects_span_machines(main)),
    };
    // As wide as the list, within the web app's bounds for a sample.
    let width = main.list_wanted().clamp(208.0, 352.0);
    // A piece of the sidebar, in its colour.
    let piece = |key: &str, name: &str| {
        col()
            .key(key.to_owned())
            .role("list")
            .label(name)
            .w(width)
            .px(8.0)
            .py(8.0)
            .gap(6.0)
            .radius(8.0)
            .fill(look.panel)
            .border(1.0, look.line)
    };
    let stage = piece("row-stage", "The card being arranged")
        .child(ground.card(&STAGE, samples(None).len(), true))
        .inert();
    let mix = samples(main.row_samples_seed());
    let cards = mix.iter().enumerate();
    let list = piece("row-samples", "Sample threads")
        .max_h(320.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .children(cards.map(|(index, sample)| ground.card(sample, index, false).inert()));
    [stage, list]
}
