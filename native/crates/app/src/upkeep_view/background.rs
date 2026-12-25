//! Background activity: the section of the page Maintenance, and the dialog of its intervals.

use rune::{El, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, SelectOption, TextInput};
use talia_native_client::everywhere::BACKGROUND;
use talia_native_client::upkeep::background::{self, Interval, Pause, Profile};

use super::{Field, back_to, edited, for_all, locked, policy, section};
use crate::app::settings::Choice;
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, TITLE};
use crate::preferences_view::{differs, marked, switch_of};
use crate::settings_page::{Pick, pick, setting, setting_noted, switch};

pub(super) fn rows(look: &Look, main: &Main, layer: &mut Vec<El>) -> El {
    let settings = &*main.upkeep_settings();
    let (current, about) = background::row(settings);
    let mut options: Vec<SelectOption> = Profile::ALL
        .iter()
        .map(|one| SelectOption::new(one.word(), one.label()))
        .collect();
    options.push(SelectOption::new("advanced", "Advanced"));
    let select = pick(
        look,
        main,
        layer,
        Pick {
            choice: Choice::Setting("upkeep-background"),
            key: "background-activity",
            name: "Background activity profile",
            options,
            current: Some(current.to_owned()),
            words: None,
            sign: None,
        },
        |main, id| match Profile::read(id) {
            Some(profile) => main.choose_background_profile(profile),
            None => main.open_background_dialog(),
        },
    );
    let configure = (current == "advanced").then(|| {
        Button::new("Configure")
            .variant(ButtonVariant::Neutral)
            .control_size(ControlSize::Regular)
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.open_background_dialog();
                }
            })
            .build(&look.kit)
            .key("background-configure")
            .label("Configure advanced background activity")
    });
    let why = policy(main, &["backgroundActivity"]);
    let reset = (background::changed(settings) && why.is_none()).then(|| {
        back_to(
            look,
            "reset-background",
            "Reset background activity to default",
            |main| main.choose_background_profile(Profile::Balanced),
        )
    });
    let controls = [Some(select), configure]
        .into_iter()
        .flatten()
        .map(|control| locked(control, why.as_deref()))
        .collect();
    let reset = reset.filter(|_| main.settings_scope().is_none());
    let controls = for_all(look, main, "backgroundActivity", controls);
    let note = differs(look, main, BACKGROUND);
    let title = "Background activity";
    let profile = setting_noted(look, title, &about, note, reset, controls).help(
        "This shared policy gates background work such as Git refreshes and provider health \
             probes after their individual intervals elapse.",
    );
    let awake = main.keeps_awake();
    let awake_why = policy(main, &["keepAwakeWhileAgentsWork"]);
    let reset = (!awake && awake_why.is_none()).then(|| {
        back_to(
            look,
            "reset-keep-awake",
            "Reset keep awake while agents work to default",
            |main| main.set_keeps_awake(true),
        )
    });
    let (control, awake) = switch_of(look, main, "keepAwakeWhileAgentsWork", awake);
    let control = control
        .key("keep-awake")
        .label("Keep awake while agents work")
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.set_keeps_awake(!awake);
            }
        });
    let keep = setting_noted(
        look,
        "Keep awake while agents work",
        "Stop the computer from going to sleep while agents are working, and let it sleep once \
         they finish. Closing a laptop lid still puts it to sleep.",
        differs(look, main, "keepAwakeWhileAgentsWork"),
        reset.filter(|_| main.settings_scope().is_none()),
        for_all(
            look,
            main,
            "keepAwakeWhileAgentsWork",
            vec![locked(control, awake_why.as_deref())],
        ),
    );
    // A policy that arrives while the dialog is open closes it.
    if main.background_dialog_open() && why.is_none() {
        dialog(look, main, layer);
    }
    section(
        look,
        "background",
        "Background activity",
        vec![
            marked(look, main, "background-activity", profile),
            marked(look, main, "keep-awake-while-agents-work", keep),
        ],
    )
}

fn interval(look: &Look, main: &Main, interval: Interval) -> El {
    let name = interval.title().to_lowercase();
    let less = format!("Decrease {name}");
    let typed = format!("{} in seconds", interval.title());
    let more = format!("Increase {name}");
    let controls = stepper(look, main, interval, [&less, &typed, &more], false);
    setting(
        look,
        interval.title(),
        interval.about(),
        None,
        vec![controls],
    )
    .key(format!("row-interval-{}", interval as usize))
}

/// The buttons and the field of one interval, with its unit. `names` say what the first button,
/// the field and the second button do; `off` is a session that may not change it.
pub(super) fn stepper(
    look: &Look,
    main: &Main,
    interval: Interval,
    [less, typed, more]: [&str; 3],
    off: bool,
) -> El {
    let field = Field::Interval(interval);
    let (fewest, _) = interval.bounds();
    let at_fewest = main.background_activity().seconds(interval) <= fewest;
    let step = |up: bool| {
        let (sign, verb, name) = if up {
            (&icons::PLUS, "Increase", more)
        } else {
            (&icons::MINUS, "Decrease", less)
        };
        let disabled = off || (!up && at_fewest);
        let square = rune::el()
            .key(format!("{verb}-{}", interval as usize))
            .size(24.0, 24.0)
            .radius(6.0)
            .center()
            .role("button")
            .focusable(!disabled)
            .disabled(disabled)
            .label(name)
            .border(1.0, look.line)
            .child(rune::icon(sign, 12.0).color(if disabled { look.faint } else { look.text }));
        if disabled {
            square
        } else {
            square
                .hover_fill(look.hover)
                .on_press(move |app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.step_background_interval(interval, up);
                    }
                })
        }
    };
    let input = TextInput::new(main.upkeep_field(field))
        .label(typed.to_owned())
        .disabled(off)
        .width(Some(72.0))
        .height(28.0)
        .text_style(SMALL)
        .on_change(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.upkeep_typed(field);
            }
        })
        .on_submit(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.upkeep_commit(field);
            }
        })
        .on_edit(move |app: &mut App| edited(app, field))
        .on_blur(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.upkeep_commit(field);
            }
        })
        .build(&look.kit)
        .key(format!("interval-{}", interval as usize));
    let unit = if main.upkeep_field(field).text.trim() == "1" {
        "second"
    } else {
        "seconds"
    };
    let controls = row()
        .key("stepper")
        .gap(6.0)
        .items_center()
        .child(step(false))
        .child(input)
        .child(step(true))
        .child(text(unit).font(SMALL).color(look.muted));
    if off { controls.opacity(0.5) } else { controls }
}

fn dialog(look: &Look, main: &Main, layer: &mut Vec<El>) {
    // The select's own list lies above the dialog.
    let mut above = Vec::new();
    let now = main.background_activity();
    let options = Profile::ALL
        .iter()
        .map(|one| SelectOption::new(one.word(), one.label()))
        .collect();
    let policy = pick(
        look,
        main,
        &mut above,
        Pick {
            choice: Choice::Setting("upkeep-shared-policy"),
            key: "shared-policy",
            name: "Shared background policy",
            options,
            current: Some(now.profile.word().to_owned()),
            words: None,
            sign: None,
        },
        |main, id| {
            if let Some(profile) = Profile::read(id) {
                main.choose_shared_policy(profile);
            }
        },
    );
    let mut rows = vec![setting(
        look,
        "Shared policy",
        "Controls whether background work may run after a subscribed interval fires.",
        None,
        vec![policy],
    )];
    rows.extend(
        Interval::ALL
            .into_iter()
            .map(|one| interval(look, main, one)),
    );
    rows.extend(Pause::ALL.into_iter().map(|pause| {
        let on = now.pauses(pause);
        let control = switch(look, on)
            .key(pause.key())
            .label(pause.title())
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.set_background_pause(pause, !on);
                }
            });
        row()
            .key(format!("row-{}", pause.key()))
            .px(16.0)
            .py(10.0)
            .gap(16.0)
            .items_center()
            .child(
                col()
                    .grow(1.0)
                    .child(text(pause.title()).font(TITLE).color(look.text)),
            )
            .child(control)
    }));
    let reset = Button::new("Reset all")
        .variant(ButtonVariant::Neutral)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.choose_background_profile(Profile::Balanced);
            }
        })
        .build(&look.kit)
        .key("background-reset-all");
    let done = Button::new("Done")
        .variant(ButtonVariant::Neutral)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_background_dialog();
            }
        })
        .build(&look.kit)
        .key("background-done")
        .autofocus();
    let body = col()
        .key("background-rows")
        .max_h(460.0)
        .scroll(rune::ScrollSpec {
            stick_bottom: false,
        })
        .children(rows);
    let parts = vec![
        text("Tune the shared power policy and the background intervals that feed it.")
            .font(SMALL.lh(18.0))
            .color(look.muted)
            .wrap(),
        body,
        row().gap(8.0).justify_end().child(reset).child(done),
    ];
    layer.push(super::asked(
        look,
        "background-dialog",
        "Background Activity".to_owned(),
        parts,
        |_, _| {},
        Main::close_background_dialog,
    ));
    layer.extend(above);
}
