//! The microphones on Settings → Voice: their order, preferred first (`MicrophoneOrderList.tsx`),
//! and the test of the one that records (`MicrophoneTest.tsx`).

use rune::{Cursor, Drag, El, Icon, Phase, Tx, col, el, icon, row, text};
use rune_kit::Slider;
use talia_native_client::dictation::order::{Entry, forgotten, moved, preferred};
use talia_native_client::time;

use crate::app::dictation::{TEST_SECONDS, TestPhase};
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, TINY, TITLE};
use crate::preferences_view::around;
use crate::tools_view::managed;

/// A square button with a drawing; unlit and not to be pressed when `press` is none.
fn square(
    look: &Look,
    key: String,
    label: String,
    drawing: &'static Icon,
    press: Option<impl Fn(&mut App) + 'static>,
) -> El {
    let on = press.is_some();
    let button = row()
        .key(key)
        .role("button")
        .label(label)
        .w(28.0)
        .h(28.0)
        .radius(6.0)
        .items_center()
        .justify_center()
        .child(icon(drawing, 14.0).color(if on { look.muted } else { look.line }));
    match press {
        Some(press) => button
            .focusable(true)
            .hover_fill(look.hover)
            .on_press(press),
        None => button.disabled(true),
    }
}

/// A button with a word.
fn worded(look: &Look, key: &str, words: &str, drawing: &'static Icon, on: bool) -> El {
    let button = row()
        .key(key.to_owned())
        .role("button")
        .label(words.to_owned())
        .h(30.0)
        .px(10.0)
        .gap(6.0)
        .radius(8.0)
        .border(1.0, look.line)
        .items_center()
        .child(icon(drawing, 14.0).color(look.muted))
        .child(text(words.to_owned()).font(SMALL).color(look.text).nowrap());
    if on {
        button.focusable(true).hover_fill(look.hover)
    } else {
        button.disabled(true)
    }
}

fn head(name: &str, about: &str, button: El) -> impl FnOnce(&Look) -> El {
    let (name, about) = (name.to_owned(), about.to_owned());
    move |look: &Look| {
        row()
            .items_center()
            .gap(12.0)
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(3.0)
                    .child(text(name).font(TITLE).color(look.text))
                    .child(text(about).font(TINY).color(look.muted).wrap()),
            )
            .child(button)
    }
}

const NO_LIST: &str = "This computer gives talia no list of microphones.";

/// A row's height: its buttons and the space over and under them.
const ROW: f32 = 36.0;

/// Takes a row to another of the `count` places. Escape puts it back.
fn grip(look: &Look, key: &str, name: &str, index: usize, count: usize) -> El {
    let dragged = key.to_owned();
    el().key(format!("microphone-grip:{key}"))
        .size(16.0, 28.0)
        .center()
        .role("button")
        .label(format!("Reorder {name}"))
        .help("Drag to reorder")
        .cursor(Cursor::Grab)
        .child(icon(&icons::GRIP, 14.0).color(look.muted))
        .on_drag(
            move |app: &mut App, drag: &mut Drag, _: &mut Tx| match drag.phase {
                Phase::Down => drag.data = index as f32,
                Phase::Move => {
                    let last = count.saturating_sub(1) as f32;
                    let to = (drag.data + (drag.dy / ROW).round()).clamp(0.0, last);
                    if let Some(main) = app.main_mut() {
                        main.drag_microphone(&dragged, to as usize);
                    }
                }
                Phase::Up => app.drop_microphone(!drag.cancelled()),
            },
        )
}

/// The rows of the order, preferred first.
fn order_list(look: &Look, main: &Main) -> El {
    let order = main.voice_device().order();
    let found = main.microphones();
    let in_use = preferred(&order, found).key();
    // Without an id of any device, which of them is connected is not known.
    let known = found.iter().any(|one| !one.id.is_empty());
    let count = order.len();
    // While one is dragged they stand as they would after the drop.
    let dragged = main.dragged_microphone();
    let order = dragged
        .and_then(|(key, to)| {
            let from = order.iter().position(|one| one.key() == key)?;
            let steps = isize::try_from(to).ok()? - isize::try_from(from).ok()?;
            moved(&order, key, steps)
        })
        .unwrap_or(order);
    let rows = order.into_iter().enumerate().map(|(at, entry)| {
        let key = entry.key();
        let device = match &entry {
            Entry::Device { id, .. } => found.iter().find(|one| one.id == *id),
            Entry::Default => None,
        };
        let name = match &entry {
            Entry::Default => "System default".to_owned(),
            Entry::Device { label, .. } if !label.is_empty() => label.clone(),
            Entry::Device { .. } => {
                device.map_or_else(|| "Saved microphone".to_owned(), |one| one.name.clone())
            }
        };
        let mark = if key == in_use {
            Some(("In use", look.done))
        } else if matches!(entry, Entry::Device { .. }) && known && device.is_none() {
            Some(("Not connected", look.muted))
        } else {
            None
        };
        let step = |steps: isize| {
            let key = key.clone();
            move |app: &mut App| {
                app.choose_voice_device(|device| {
                    if let Some(order) = moved(&device.order(), &key, steps) {
                        device.set_order(order);
                    }
                });
            }
        };
        let forget = matches!(entry, Entry::Device { .. }).then(|| {
            let key = key.clone();
            move |app: &mut App| {
                app.choose_voice_device(|device| {
                    device.set_order(forgotten(&device.order(), &key));
                });
            }
        });
        let buttons = row()
            .key(format!("microphone-moves:{key}"))
            .gap(2.0)
            .child(square(
                look,
                format!("microphone-up:{key}"),
                format!("Move {name} up"),
                &icons::CHEVRON_UP,
                (at > 0).then(|| step(-1)),
            ))
            .child(square(
                look,
                format!("microphone-down:{key}"),
                format!("Move {name} down"),
                &icons::CHEVRON_DOWN,
                (at + 1 < count).then(|| step(1)),
            ))
            .child(match forget {
                Some(forget) => square(
                    look,
                    format!("microphone-forget:{key}"),
                    format!("Forget {name}"),
                    &icons::CLOSE,
                    Some(forget),
                ),
                None => el().w(28.0),
            });
        let label = name.clone();
        let line = row()
            .key(format!("microphone-row:{key}"))
            .role("listitem")
            .label(mark.map_or_else(|| name.clone(), |(words, _)| format!("{name}, {words}")))
            .px(10.0)
            .py(4.0)
            .gap(8.0)
            .items_center()
            .child(
                text((at + 1).to_string())
                    .font(TINY)
                    .color(look.muted)
                    .w(14.0),
            )
            .child(
                text(name)
                    .font(SMALL)
                    .color(look.text)
                    .grow(1.0)
                    .min_w(0.0)
                    .wrap(),
            )
            .children(mark.map(|(words, color)| text(words).font(TINY).color(color).nowrap()))
            .child(grip(look, &key, &label, at, count))
            .child(buttons);
        if dragged.is_some_and(|(one, _)| one == key) {
            line.radius(8.0).fill(look.hover)
        } else {
            line
        }
    });
    col()
        .key("microphone-order")
        .role("list")
        .label("Microphones, preferred first")
        .radius(10.0)
        .border(1.0, look.line)
        .padding(2.0)
        .children(rows.collect::<Vec<_>>())
}

fn clock(seconds: f32) -> String {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a few seconds"
    )]
    let whole = seconds.max(0.0) as u32;
    format!("{}:{:02}", whole / 60, whole % 60)
}

fn said(words: String, color: rune::Color) -> El {
    text(words).font(TINY).color(color).nowrap().min_w(0.0)
}

/// What the test shows under its row, with what closes it.
fn panel(look: &Look, phase: &TestPhase) -> El {
    let close = match phase {
        TestPhase::Ready(_) => "Discard recording",
        _ => "Cancel microphone test",
    };
    let inside: Vec<El> = match phase {
        TestPhase::Asking(_) => vec![
            said("Opening microphone…".to_owned(), look.muted)
                .role("status")
                .grow(1.0),
        ],
        TestPhase::Failed(why) => vec![
            text(why.clone())
                .font(TINY)
                .color(look.failed)
                .role("alert")
                .grow(1.0)
                .min_w(0.0)
                .wrap(),
        ],
        TestPhase::Recording(taking) => {
            let time = format!(
                "{} / {}",
                clock(f32::from(u8::try_from(taking.seconds()).unwrap_or(0))),
                clock(10.0)
            );
            debug_assert_eq!(TEST_SECONDS, 10);
            vec![
                el().w(8.0).h(8.0).radius(4.0).fill(look.failed),
                row()
                    .key("microphone-level")
                    .label(format!(
                        "Microphone input level {:.0}%",
                        taking.level * 100.0
                    ))
                    .w(96.0)
                    .h(6.0)
                    .radius(3.0)
                    .fill(look.line)
                    .child(
                        el().w(96.0 * taking.level)
                            .h(6.0)
                            .radius(3.0)
                            .fill(look.done),
                    ),
                el().grow(1.0),
                said(time, look.muted),
            ]
        }
        TestPhase::Ready(played) => {
            let (label, drawing) = if played.playing {
                ("Pause recording", &icons::PAUSE)
            } else {
                ("Play recording", &icons::PLAY)
            };
            let play = square(
                look,
                "microphone-play".to_owned(),
                label.to_owned(),
                drawing,
                Some(|app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.play_mic_test();
                    }
                }),
            );
            let middle = match played.failed {
                Some(why) => text(why)
                    .font(TINY)
                    .color(look.failed)
                    .role("alert")
                    .grow(1.0)
                    .min_w(0.0)
                    .wrap(),
                None => row().grow(1.0).min_w(0.0).child(
                    Slider::new("microphone-position", played.position)
                        .range(0.0..=played.seconds.max(0.1))
                        .step(0.1)
                        .label("Recording playback position")
                        .hide_label()
                        .width(220.0)
                        .value_text(clock(played.position))
                        .on_change(|app: &mut App, value: f32, _| {
                            if let Some(main) = app.main_mut() {
                                main.seek_mic_test(value);
                            }
                        })
                        .build(&look.kit),
                ),
            };
            let time = format!("{} / {}", clock(played.position), clock(played.seconds));
            vec![play, middle, said(time, look.muted)]
        }
    };
    row()
        .key("microphone-test-panel")
        .min_h(40.0)
        .px(8.0)
        .gap(10.0)
        .radius(8.0)
        .fill(look.hover)
        .items_center()
        .children(inside)
        .child(square(
            look,
            "microphone-test-discard".to_owned(),
            close.to_owned(),
            &icons::CLOSE,
            Some(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.discard_mic_test();
                }
            }),
        ))
}

fn test(look: &Look, main: &Main) -> El {
    let phase = main.mic_test();
    let button = match phase {
        Some(TestPhase::Recording(_)) => {
            worded(look, "microphone-test", "Stop", &icons::STOP, true)
                .label("Stop recording")
                .on_press(|app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.stop_mic_test();
                    }
                })
        }
        Some(TestPhase::Asking(_)) => {
            worded(look, "microphone-test", "Stop", &icons::STOP, false).label("Stop recording")
        }
        _ => {
            let (words, drawing) = if matches!(phase, Some(TestPhase::Ready(_))) {
                ("Record again", &icons::ROTATE)
            } else {
                ("Record", &icons::MIC)
            };
            worded(look, "microphone-test", words, drawing, true).on_press(|app: &mut App| {
                app.only_this_records();
                if let Some(main) = app.main_mut() {
                    main.record_mic_test();
                }
            })
        }
    };
    let about = "Record ten seconds and play it back. The audio stays on this device.";
    col()
        .key("voice-mic-test")
        .px(16.0)
        .py(14.0)
        .gap(8.0)
        .child(head("Test microphone", about, button)(look))
        .children(phase.map(|phase| panel(look, phase)))
}

/// The rows of the microphones and of their test.
pub fn rows(look: &Look, main: &Main) -> Vec<El> {
    let can = main.can_look_for_microphones();
    let refresh = worded(
        look,
        "microphone-refresh",
        "Refresh microphones",
        &icons::ROTATE,
        can,
    )
    .on_press(|app: &mut App| {
        let now = app.time();
        if let Some(main) = app.main_mut() {
            main.refresh_microphones(now);
        }
    });
    let refresh = managed(refresh, (!can).then_some(NO_LIST));
    let said = match main.looked_for_microphones() {
        Some((at, words)) => Some(format!(
            "{words} \u{b7} looked at {}",
            time::of_day_to_the_second(at)
        )),
        None => (!can).then(|| NO_LIST.to_owned()),
    };
    let about = "Voice input uses the first connected microphone in this list.";
    let order = col()
        .key("voice-microphones")
        .px(16.0)
        .py(14.0)
        .gap(12.0)
        .child(head("Microphone", about, refresh)(look))
        .children(said.map(|said| {
            col()
                .key("microphone-looked")
                .role("status")
                .label(said.clone())
                .child(text(said).font(TINY).color(look.muted).wrap())
        }))
        .child(order_list(look, main));
    vec![
        around(look, main, "voice-microphone", order),
        around(look, main, "microphone-test", test(look, main)),
    ]
}
