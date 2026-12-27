//! The chip of a voice message: a pill with a play button, the waveform and the time left (the
//! web app's `AudioPreview` with `voice`). In a message being written it ends in "Discard
//! recording"; in a sent one its time opens the file and a button saves it.

use rune::{
    Color, Cursor, Drag, El, Icon, Key, KeyEvent, Mods, Phase, Tx, col, el, icon, row, text,
};
use talia_native_client::attached::Attached;
use talia_native_client::places::files::{File, Upload};

use crate::app::dictation::Voice;
use crate::app::{App, Main};
use crate::look::{Look, TINY};
use crate::{icons, media};

/// `w-60`.
const WIDTH: f32 = 240.0;
const BAR: f32 = 2.5;
const LOWEST: f32 = 3.0;
const HIGHEST: f32 = 26.0;
/// How far an arrow key moves.
const STEP: f32 = 5.0;
/// The longest recording that is fetched before it is asked for (`useVoiceSource`).
const FETCHED: f32 = 60.0;
const FAILED: &str = "Audio unavailable. Open the file or retry playback.";

/// `m:ss`.
fn clock(seconds: f32) -> String {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the length of a file of at most 50 MB"
    )]
    let seconds = seconds.round().max(0.0) as u32;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// A round button with a drawing.
fn round(look: &Look, key: String, label: String, drawing: &'static Icon, color: Color) -> El {
    el().key(key)
        .role("button")
        .focusable(true)
        .label(label.clone())
        .help(label)
        .size(26.0, 26.0)
        .radius(13.0)
        .center()
        .hover_fill(look.hover)
        .child(icon(drawing, 12.0).color(color))
}

/// How an element is told from another recording's.
fn keyed(of: &Voice) -> String {
    match of {
        Voice::Attached(tag) => tag.to_string(),
        Voice::Sent(id) => id.clone(),
    }
}

fn waveform(look: &Look, thread: &str, of: &Voice, position: f32, total: f32, peaks: &[f32]) -> El {
    #[expect(clippy::cast_precision_loss, reason = "a few bars")]
    let count = peaks.len().max(1) as f32;
    #[expect(clippy::cast_precision_loss, reason = "a few bars")]
    let bars = peaks.iter().enumerate().map(|(index, peak)| {
        let played = position == 0.0 || (index as f32 / count) < position / total.max(f32::EPSILON);
        el().w(BAR)
            .h(LOWEST + peak * (HIGHEST - LOWEST - 3.0))
            .radius(BAR / 2.0)
            .fill(look.link.alpha(if played { 1.0 } else { 0.36 }))
    });
    let (dragged, arrowed) = (thread.to_owned(), thread.to_owned());
    let (of_drag, of_key) = (of.clone(), of.clone());
    row()
        .key(format!("recording-position-{}", keyed(of)))
        .role("slider")
        .focusable(true)
        .label("Recording playback position")
        .range_value(f64::from(position), 0.0, f64::from(total))
        .cursor(Cursor::Pointer)
        .grow(1.0)
        .min_w(0.0)
        .h(32.0)
        .items_center()
        .justify_between()
        .radius(6.0)
        .hit()
        .children(bars)
        .on_drag(move |app: &mut App, drag: &mut Drag, _: &mut Tx| {
            if matches!(drag.phase, Phase::Down | Phase::Move)
                && drag.w > 0.0
                && let Some(main) = app.main_mut()
            {
                let at = drag.x / drag.w * total;
                main.seek_recording(&dragged, of_drag.clone(), total, at);
            }
        })
        .on_key(move |app: &mut App, event: &KeyEvent, _: &mut Tx| {
            let step = match event.key {
                Key::Left if event.mods == Mods::NONE => -STEP,
                Key::Right if event.mods == Mods::NONE => STEP,
                _ => return false,
            };
            if let Some(main) = app.main_mut() {
                let at = main.recording_chip(&of_key).position;
                main.seek_recording(&arrowed, of_key.clone(), total, at + step);
            }
            true
        })
}

/// What is left of it, in words.
fn left(main: &Main, of: &Voice, total: f32) -> String {
    let chip = main.recording_chip(of);
    if chip.failed {
        "Unavailable".to_owned()
    } else {
        clock((total - chip.position).max(1.0))
    }
}

/// The pill with its play button and waveform; the time and what ends it are added.
fn pill(look: &Look, main: &Main, thread: &str, of: &Voice, total: f32, peaks: &[f32]) -> El {
    let chip = main.recording_chip(of);
    let (label, drawing) = if chip.failed {
        (FAILED, &icons::WARNING)
    } else if chip.playing {
        ("Pause recording", &icons::PAUSE)
    } else if chip.loading {
        ("Loading recording", &icons::PAUSE)
    } else {
        ("Play recording", &icons::PLAY)
    };
    let (played, which) = (thread.to_owned(), of.clone());
    let play = round(
        look,
        format!("play-recording-{}", keyed(of)),
        label.to_owned(),
        drawing,
        if chip.failed { look.failed } else { look.link },
    )
    .on_press(move |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.play_recording(&played, which.clone(), total);
        }
    });
    row()
        .key("recording-pill")
        .w(WIDTH)
        .h(34.0)
        .pl(4.0)
        .pr(4.0)
        .gap(6.0)
        .radius(17.0)
        .items_center()
        .fill(look.link.alpha(0.1))
        .child(play)
        .child(waveform(look, thread, of, chip.position, total, peaks))
}

/// The chip of a sent recording of `thread`, `total` seconds long.
pub(crate) fn sent(look: &Look, main: &Main, thread: &str, file: &Attached, total: f32) -> El {
    let of = Voice::Sent(file.id.clone());
    let peaks = main.sent_peaks(&file.id);
    let (id, name) = (file.id.clone(), file.name.clone());
    // "Audio preview": the file itself, where it can also be saved.
    let time = el()
        .key("open-recording")
        .role("button")
        .focusable(true)
        .label("Audio preview")
        .px(6.0)
        .h(24.0)
        .center()
        .radius(6.0)
        .hover_fill(look.hover)
        .child(
            text(left(main, &of, total))
                .font(TINY)
                .color(look.link)
                .nowrap(),
        )
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.stop_recording_player(None);
                main.open_attachment(&id, &name);
            }
        });
    // Nothing of a message on its way is got from the server yet.
    let save = (!file.sending).then(|| {
        round(
            look,
            "download".to_owned(),
            format!("Download {}", file.label()),
            &icons::DOWNLOAD,
            look.link,
        )
        .on_press(media::saves(file))
    });
    let wanted = file.id.clone();
    let shown = col()
        .key(format!("file-{}", file.id))
        .role("listitem")
        .label(file.name.as_str())
        .child(
            pill(look, main, thread, &of, total, &peaks)
                .child(time)
                .children(save),
        );
    if total > FETCHED {
        return shown;
    }
    shown.on_mount(move |app: &mut App, _| {
        if let Some(main) = app.main_mut() {
            main.want_sound(&wanted);
        }
    })
}

/// The chip of `file`, a voice message `total` seconds long, in the message of `thread`. An
/// upload that failed says why under it and can be tried again, as any file's can.
pub(crate) fn chip(look: &Look, main: &Main, thread: &str, file: &File, total: f32) -> El {
    let tag = file.tag;
    let of = Voice::Attached(tag);
    let peaks = main.recording_peaks(tag, &file.bytes);
    let removed = thread.to_owned();
    let discard = round(
        look,
        format!("remove-file-{tag}"),
        "Discard recording".to_owned(),
        &icons::CLOSE,
        look.muted,
    )
    .on_press(move |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.stop_recording_player(Some(tag));
            main.remove_file(&removed, tag);
        }
    });
    let pill = pill(look, main, thread, &of, total, &peaks)
        .child(
            text(left(main, &of, total))
                .font(TINY)
                .color(look.link)
                .nowrap(),
        )
        .child(discard);
    let failed = match &file.upload {
        Upload::Failed(why) => {
            let retried = thread.to_owned();
            let retry = round(
                look,
                format!("retry-file-{tag}"),
                format!("Retry upload for {}", file.name),
                &icons::ROTATE,
                look.muted,
            )
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.retry_file(&retried, tag);
                }
            });
            Some(
                row()
                    .gap(6.0)
                    .pl(10.0)
                    .items_center()
                    .child(
                        text(why.clone())
                            .font(TINY)
                            .color(look.failed)
                            .role("alert")
                            .shrink()
                            .min_w(0.0)
                            .truncate(),
                    )
                    .child(retry),
            )
        }
        _ => None,
    };
    let under_way = (file.upload == Upload::UnderWay)
        .then(|| text("Uploading...").font(TINY).color(look.muted));
    col()
        .key(format!("file-{tag}"))
        .role("listitem")
        .label(file.name.as_str())
        .gap(2.0)
        .child(
            row()
                .gap(8.0)
                .items_center()
                .child(pill)
                .children(under_way),
        )
        .children(failed)
}
