//! What is drawn of the page Diagnostics: processes, traces, the resource monitor and where
//! telemetry is sent, in the web app's order.

use rune::{Color, El, Key, KeyEvent, TextEdit, Tx, col, el, row, text};
use rune_kit::TextInput;
use talia_native_client::time::Millis;
use talia_native_client::upkeep::diagnostics::{self as figures, Process as Live};
use talia_native_client::upkeep::export::{self, Signal, Tone};
use talia_native_client::upkeep::telemetry::{
    self, Aggregate, Bucket, Identity, Process, Snapshot, Source,
};
use talia_native_client::usage;
use talia_native_parts::button::{Button, IconButton, Size, Square, Variant};
use talia_native_parts::choices::{Choice, Segmented};
use talia_native_parts::values;

use super::note;
use crate::app::upkeep::diagnostics::From;
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, TINY, TITLE};
use crate::preferences_view::marked;
use crate::settings_page::{card, heading};

/// A column of a table: its head and its width; the one without a width takes the rest.
type Column = (&'static str, Option<f32>);

#[expect(clippy::cast_precision_loss, reason = "a count on the screen")]
fn counted(count: u64) -> String {
    usage::count(count as f64)
}

pub(super) fn page(look: &Look, app: &App, main: &Main, layer: &mut Vec<El>) -> El {
    let page = col().key("settings-diagnostics").gap(20.0);
    let refused = match main.diagnostics_access() {
        None => Some("Checking diagnostics access…"),
        Some(Err(())) => Some("Could not check this connection's access to diagnostics and usage."),
        Some(Ok(access)) if !access.read => {
            Some("This connection does not have access to diagnostics and usage.")
        }
        Some(Ok(_)) => None,
    };
    if let Some(words) = refused {
        return page.child(note(look, "diagnostics-access", words));
    }
    if main.asking_signal().is_some() {
        layer.push(question(look, main));
    }
    let older = main.older_shown().then(|| older(look, main, app.now));
    page.child(overview(look, main))
        .child(processes(look, main, app.now))
        .children(traces(look, main, app.now))
        .child(monitor(look, main, app.now))
        .child(host(look, main))
        .child(timeline(look, main))
        .child(tree(look, main))
        .child(attribution(look, main))
        .children(older)
        .child(marked(
            look,
            main,
            "telemetry-export",
            export_form(look, main),
        ))
}

/// A section with what can be done beside its name.
fn headed(look: &Look, key: &str, name: &str, actions: Vec<El>, body: Vec<El>) -> El {
    under(key, head(look, name, actions), body)
}

fn head(look: &Look, name: &str, actions: Vec<El>) -> El {
    row()
        .gap(8.0)
        .items_center()
        .child(col().grow(1.0).child(heading(look, name)))
        .children(actions)
}

fn under(key: &str, head: El, body: Vec<El>) -> El {
    col()
        .key(key.to_owned())
        .gap(10.0)
        .child(head)
        .children(body)
}

fn faint(look: &Look, key: &str, words: String) -> El {
    text(words).font(TINY).color(look.muted).key(key.to_owned())
}

fn button(
    look: &Look,
    key: String,
    words: &str,
    disabled: bool,
    on_press: impl Fn(&mut Main) + 'static,
) -> El {
    Button::new(words)
        .variant(Variant::Secondary)
        .size(Size::Xs)
        .disabled(disabled)
        .build(look.paint())
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                on_press(main);
            }
        })
        .key(key)
}

/// A small square that is a button with a sign.
fn sign(
    look: &Look,
    key: String,
    name: String,
    of: &'static rune::Icon,
    disabled: bool,
    on_press: impl Fn(&mut App, &mut Tx) + 'static,
) -> El {
    IconButton::new(of, name.clone())
        .size(Square::Micro)
        .icon_size(12.0)
        .disabled(disabled)
        .help(name)
        .build(look.paint())
        .key(key)
        .on_press(on_press)
}

fn words(look: &Look, words: impl Into<String>) -> El {
    text(words.into()).font(SMALL).color(look.text).wrap()
}

/// A span's dotted name wraps between its parts, as the web app's does (`SpanName`), and inside one
/// only where a part has no room at all.
fn span_name(look: &Look, name: &str) -> El {
    words(look, name.replace('.', ".\u{200B}")).wrap_anywhere()
}

fn quiet(look: &Look, words: impl Into<String>) -> El {
    text(words.into()).font(TINY).color(look.muted).wrap()
}

/// The least room for what a row is about. Where the page leaves it less, what stands after it goes
/// into a line of its own, in every row and in the head alike.
const WORDS: f32 = 170.0;

fn cells(columns: &[Column], cells: Vec<El>) -> El {
    let (mut line, mut after) = (Vec::new(), Vec::new());
    let mut is_after = false;
    for ((name, width), cell) in columns.iter().zip(cells) {
        let held = col().key((*name).to_owned()).min_w(0.0).child(cell);
        let held = match width {
            // Numbers and times stand to the right; the names of spans do not.
            Some(width) if *name == "Span" => held.w(*width),
            Some(width) => held.w(*width).items_end(),
            None => {
                is_after = true;
                line.push(held.grow(1.0).shrink().flex_basis(WORDS));
                continue;
            }
        };
        if is_after {
            after.push(held);
        } else {
            line.push(held);
        }
    }
    let after = (!after.is_empty()).then(|| {
        row()
            .key("after")
            .max_w_full()
            .flex_wrap()
            .justify_end()
            .gap(10.0)
            .children(after)
    });
    let line = row()
        .gap(10.0)
        .items_start()
        .flex_wrap()
        .px(14.0)
        .py(8.0)
        .children(line)
        .children(after);
    // What is first has its place at the left, also alone in its line.
    if columns.first().is_some_and(|(_, width)| width.is_none()) {
        line.justify_end()
    } else {
        line
    }
}

/// A framed table with a head, or the words of an empty one.
fn table(
    look: &Look,
    key: &str,
    columns: &[Column],
    rows: Vec<(String, Vec<El>)>,
    empty: &str,
) -> El {
    if rows.is_empty() {
        let empty = col().px(16.0).py(14.0).child(quiet(look, empty));
        return card(look, vec![empty]).key(format!("{key}-empty"));
    }
    let head = columns
        .iter()
        .map(|(name, _)| text((*name).to_owned()).font(TINY).color(look.faint))
        .collect();
    let mut all = vec![cells(columns, head).key("head")];
    all.extend(
        rows.into_iter()
            .map(|(id, row)| cells(columns, row).key(id).role("row")),
    );
    card(look, all).key(key.to_owned())
}

/// A text that can be long: its start, and a button for the whole.
fn long(look: &Look, main: &Main, key: String, value: &str, more: &'static str) -> El {
    const SHOWN: usize = 120;
    let cut = value.chars().count() > SHOWN || value.contains('\n');
    if !cut {
        return quiet(look, value.to_owned());
    }
    let whole = main.text_shown_whole(&key);
    let shown = if whole {
        value.to_owned()
    } else {
        let line = value.lines().next().unwrap_or_default();
        let start: String = line.chars().take(SHOWN).collect();
        format!("{start}…")
    };
    let toggle = if whole { "Show less" } else { more };
    let at = key.clone();
    col()
        .gap(3.0)
        .child(
            text(shown)
                .font(TINY)
                .color(look.muted)
                .selectable(true)
                .wrap(),
        )
        .child(
            el().key(format!("more-{key}"))
                .role("button")
                .focusable(true)
                .expanded(whole)
                .label(toggle)
                .child(text(toggle).font(TINY).color(look.text))
                .on_press(move |app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.show_text_whole(&at);
                    }
                }),
        )
}

/// A tile has no less room than this while another can stand under it.
const TILE: f32 = 150.0;

/// Tiles beside each other, and under each other where the page has no room for all of them.
fn beside() -> El {
    row().gap(8.0).flex_wrap()
}

/// Name, value and what it counts, as a small card.
fn tile(look: &Look, key: &str, name: &str, value: String, detail: String, help: &str) -> El {
    let tile = col()
        .key(key.to_owned())
        .role("group")
        .label(format!("{name}: {value}"))
        .grow(1.0)
        .shrink()
        .flex_basis(TILE)
        .min_w(0.0)
        .px(12.0)
        .py(10.0)
        .gap(3.0)
        .radius(values::ROW_CARD)
        .border(1.0, look.line)
        .fill(look.raised)
        .child(
            text(name.to_owned())
                .font(TINY)
                .color(look.muted)
                .truncate(),
        )
        .child(text(value).font(TITLE).color(look.text).truncate())
        .child(text(detail).font(TINY).color(look.faint).truncate());
    if help.is_empty() {
        tile
    } else {
        tile.help(help.to_owned())
    }
}

fn overview(look: &Look, main: &Main) -> El {
    let data = main.diagnostics().processes.data.as_ref();
    let failed = main.diagnostics().processes.error.is_some();
    let unknown = data.map_or(failed, figures::Processes::unmeasured);
    let total = |known: Option<String>| {
        if unknown {
            "-".to_owned()
        } else {
            known.unwrap_or_else(|| "...".to_owned())
        }
    };
    let pid = data.map_or_else(|| "...".to_owned(), |one| one.server_pid.to_string());
    let cpu = data.map(|one| format!("{}%", figures::cpu_percent(one.total_cpu_percent)));
    #[expect(clippy::cast_precision_loss, reason = "a size on the screen")]
    let memory = data.map(|one| figures::bytes(one.total_rss_bytes as f64));
    let count = data.map(|one| counted(one.process_count));
    let tiles = beside()
        .child(tile(
            look,
            "server-pid",
            "Server PID",
            pid,
            String::new(),
            "",
        ))
        .child(tile(
            look,
            "total-cpu",
            "CPU",
            total(cpu),
            String::new(),
            "Total CPU across live child processes of the current server process. The desktop \
             shell and other parent processes are not included.",
        ))
        .child(tile(
            look,
            "total-memory",
            "Memory",
            total(memory),
            String::new(),
            "Total resident memory across live child processes of the current server process. The \
             desktop shell and other parent processes are not included.",
        ))
        .child(tile(
            look,
            "child-processes",
            "Child processes",
            total(count),
            String::new(),
            "",
        ));
    headed(look, "overview", "Overview", Vec::new(), vec![tiles])
}

/// The indented name of a row of a tree, with its fold and the line under it.
fn name_cell(
    look: &Look,
    depth: u32,
    fold: Option<El>,
    name: String,
    detail: String,
    command: &str,
) -> El {
    let fold = fold.unwrap_or_else(|| el().size(20.0, 20.0));
    #[expect(clippy::cast_precision_loss, reason = "at most seven steps")]
    let indent = depth.min(7) as f32 * 10.0;
    let held = row().pl(indent).gap(6.0).items_start().child(fold).child(
        col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(text(name).font(SMALL).color(look.text).truncate())
            .child(text(detail).font(TINY).color(look.muted).truncate()),
    );
    if command.is_empty() {
        held
    } else {
        held.help(command.to_owned())
    }
}

/// `INT` and `KILL` of a process.
fn signals(look: &Look, main: &Main, identity: Identity, name: &str, from: From) -> El {
    let disabled = !main.may_signal(identity);
    let one = |signal: &'static str, short: &'static str, variant: Variant| {
        let name = name.to_owned();
        Button::new(short)
            .variant(variant)
            .size(Size::Xs)
            .disabled(disabled)
            .help(format!("Send {signal}"))
            .build(look.paint())
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.ask_signal(identity, signal, name.clone(), from);
                }
            })
            .key(format!("{signal}-{}", identity.pid))
            .label(format!("Send {signal} to PID {}", identity.pid))
    };
    row()
        .gap(4.0)
        .child(one("SIGINT", "INT", Variant::Secondary))
        .child(one("SIGKILL", "KILL", Variant::DestructiveOutline))
}

fn processes(look: &Look, main: &Main, now: Millis) -> El {
    let query = &main.diagnostics().processes;
    let data = query.data.as_ref();
    let checked = figures::checked(data.map(|one| one.read_at.as_str()), now);
    let actions = vec![
        faint(look, "processes-checked", checked),
        sign(
            look,
            "refresh-processes".to_owned(),
            "Refresh process diagnostics".to_owned(),
            &icons::SYNC,
            query.pending,
            |app, _| {
                if let Some(main) = app.main_mut() {
                    main.ask_processes();
                }
            },
        ),
    ];
    let mut body = Vec::new();
    let failed = data
        .and_then(|one| one.error.as_ref())
        .map(|one| one.message.clone())
        .or_else(|| query.error.clone());
    if let Some(why) = &failed {
        body.push(note(look, "processes-note", why));
    }
    let unmeasured = data.map_or(query.error.is_some(), figures::Processes::unmeasured);
    if !unmeasured {
        let columns: [Column; 4] = [
            ("Process", None),
            ("CPU", Some(56.0)),
            ("Memory", Some(76.0)),
            ("Signal", Some(108.0)),
        ];
        let rows = data
            .map(|all| all.visible(|pid| main.process_folded(pid)))
            .unwrap_or_default()
            .into_iter()
            .map(|one| process_row(look, main, one))
            .collect();
        let empty = if data.is_none() && query.pending {
            "Loading live processes..."
        } else {
            "No live descendant processes found."
        };
        body.push(table(look, "processes", &columns, rows, empty));
    }
    headed(look, "live-processes", "Live processes", actions, body)
}

fn process_row(look: &Look, main: &Main, one: &Live) -> (String, Vec<El>) {
    let name = one.title();
    let pid = one.pid;
    let folded = main.process_folded(pid);
    let fold = (!one.child_pids.is_empty()).then(|| {
        let verb = if folded { "Expand" } else { "Collapse" };
        sign(
            look,
            format!("fold-{pid}"),
            format!("{verb} {name} {pid}"),
            if folded {
                &icons::CHEVRON
            } else {
                &icons::CHEVRON_DOWN
            },
            false,
            move |app, _| {
                if let Some(main) = app.main_mut() {
                    main.fold_process(pid);
                }
            },
        )
    });
    let command = format!("{}: {}", one.kind(), one.command);
    let identity = Identity {
        pid,
        start_time_ms: one.start_time_ms,
    };
    #[expect(clippy::cast_precision_loss, reason = "a size on the screen")]
    let memory = figures::bytes(one.rss_bytes as f64);
    let row = vec![
        name_cell(
            look,
            one.depth,
            fold,
            name.clone(),
            format!("PID {pid}"),
            &command,
        ),
        words(look, format!("{}%", figures::cpu_percent(one.cpu_percent))),
        words(look, memory),
        signals(look, main, identity, &name, From::Processes),
    ];
    (format!("process-{pid}"), row)
}

/// The trace files' sections.
fn traces(look: &Look, main: &Main, now: Millis) -> Vec<El> {
    let query = &main.diagnostics().traces;
    let data = query.data.as_ref();
    let checked = figures::checked(data.map(|one| one.read_at.as_str()), now);
    let actions = vec![
        // It gives way where the line is full, not the button at the end.
        faint(look, "traces-checked", checked)
            .truncate()
            .shrink()
            .min_w(0.0),
        button(
            look,
            "open-logs".to_owned(),
            "Open logs folder",
            !main.may_open_logs(),
            Main::open_logs_folder,
        ),
        sign(
            look,
            "refresh-traces".to_owned(),
            "Refresh trace diagnostics".to_owned(),
            &icons::SYNC,
            query.pending,
            |app, _| {
                if let Some(main) = app.main_mut() {
                    main.ask_traces();
                }
            },
        ),
    ];
    let count = |value: Option<u64>| value.map_or_else(|| "...".to_owned(), counted);
    let top = data
        .and_then(|one| one.common_failures.first())
        .map_or_else(
            || "Spans that ended with an error.".to_owned(),
            |top| format!("{} in {}", counted(top.count), top.name),
        );
    let failures = data.map_or_else(
        || "...".to_owned(),
        |one| match one.failure_count {
            0 => "None".to_owned(),
            count => format!("{} failed", counted(count)),
        },
    );
    let slow = data.map_or_else(
        || "Spans at or above the slow-span threshold.".to_owned(),
        |one| {
            format!(
                "Spans that took {} or longer.",
                figures::duration(one.slow_span_threshold_ms)
            )
        },
    );
    let line = |key: &str, name: &str, about: String, value: String, color: Color| {
        row()
            .key(key.to_owned())
            .role("group")
            .label(format!("{name}: {value}"))
            .px(16.0)
            .py(12.0)
            .gap(16.0)
            .items_center()
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(2.0)
                    .child(text(name.to_owned()).font(TITLE).color(look.text))
                    .child(quiet(look, about)),
            )
            .child(text(value).font(SMALL).color(color))
    };
    let failed = data.is_some_and(|one| one.failure_count > 0);
    let slowed = data.is_some_and(|one| one.slow_span_count > 0);
    let mut rows = vec![
        line(
            "trace-spans",
            "Spans",
            "Recorded in the current trace files.".to_owned(),
            count(data.map(|one| one.record_count)),
            look.text,
        ),
        line(
            "trace-failures",
            "Failures",
            top,
            failures,
            if failed { look.failed } else { look.muted },
        ),
        line(
            "trace-slow",
            "Slow spans",
            slow,
            count(data.map(|one| one.slow_span_count)),
            if slowed { look.waiting } else { look.muted },
        ),
    ];
    if let Some(one) = data.filter(|one| one.parse_error_count > 0) {
        rows.push(line(
            "trace-parse-errors",
            "Parse errors",
            "Trace lines that could not be read.".to_owned(),
            counted(one.parse_error_count),
            look.waiting,
        ));
    }
    let mut body = vec![card(look, rows).key("trace-totals")];
    if let Some(failed) = data.and_then(|one| one.error.as_ref()) {
        let partial = data.is_some_and(|one| one.partial_failure == Some(true));
        let words = if partial {
            format!(
                "Some trace files could not be read, so diagnostics may be incomplete. {}",
                failed.message
            )
        } else {
            failed.message.clone()
        };
        body.push(note(look, "traces-failed", &words));
    }
    if let Some(why) = &query.error {
        body.push(note(look, "traces-refused", why));
    }
    let mut all = vec![headed(
        look,
        "trace-diagnostics",
        "Trace diagnostics",
        actions,
        body,
    )];
    all.extend(span_tables(look, main, now));
    all
}

fn span_tables(look: &Look, main: &Main, now: Millis) -> Vec<El> {
    let query = &main.diagnostics().traces;
    let data = query.data.as_ref();
    let loading = data.is_none() && query.pending;
    let empty = |waiting: &'static str, none: &'static str| if loading { waiting } else { none };
    let when = |at: &str| talia_native_client::issues::ago(at, now);
    let section =
        |key: &str, name: &str, table: El| headed(look, key, name, Vec::new(), vec![table]);

    let columns: [Column; 2] = [("Span", Some(220.0)), ("Cause", None)];
    let rows = data
        .into_iter()
        .flat_map(|one| &one.latest_failures)
        .map(|one| {
            let id = format!("{}:{}", one.trace_id, one.span_id);
            let span = col()
                .w_full()
                .gap(2.0)
                .child(span_name(look, &one.name))
                .child(quiet(
                    look,
                    format!(
                        "{} · {}",
                        figures::duration(one.duration_ms),
                        when(&one.ended_at)
                    ),
                ));
            let cause = long(
                look,
                main,
                format!("latest-{id}"),
                &one.cause,
                "Show full cause",
            );
            (id, vec![span, cause])
        })
        .collect();
    let latest = table(
        look,
        "latest-failures",
        &columns,
        rows,
        empty("Loading failures...", "No failed spans found."),
    );

    let columns: [Column; 3] = [
        ("Span", Some(200.0)),
        ("Cause", None),
        ("Count", Some(48.0)),
    ];
    let rows = data
        .into_iter()
        .flat_map(|one| &one.common_failures)
        .enumerate()
        .map(|(at, one)| {
            let span = col()
                .w_full()
                .gap(2.0)
                .child(span_name(look, &one.name))
                .child(quiet(look, format!("Last {}", when(&one.last_seen_at))));
            let cause = long(
                look,
                main,
                format!("common-{at}"),
                &one.cause,
                "Show full cause",
            );
            (
                format!("common-{at}"),
                vec![span, cause, words(look, counted(one.count))],
            )
        })
        .collect();
    let common = table(
        look,
        "common-failures",
        &columns,
        rows,
        empty("Loading failure groups...", "No repeated failures found."),
    );

    let columns: [Column; 3] = [
        ("Span", None),
        ("Duration", Some(80.0)),
        ("Ended", Some(80.0)),
    ];
    let rows = data
        .into_iter()
        .flat_map(|one| &one.slowest_spans)
        .map(|one| {
            let id = format!("{}:{}", one.trace_id, one.span_id);
            let span = col()
                .w_full()
                .gap(2.0)
                .child(span_name(look, &one.name))
                .child(trace_id(look, &id, &one.trace_id));
            let row = vec![
                span,
                words(look, figures::duration(one.duration_ms)),
                quiet(look, when(&one.ended_at)),
            ];
            (id, row)
        })
        .collect();
    let slowest = table(
        look,
        "slowest-spans",
        &columns,
        rows,
        empty("Loading slow spans...", "No spans found."),
    );

    let columns: [Column; 3] = [
        ("Time", Some(72.0)),
        ("Span", Some(200.0)),
        ("Message", None),
    ];
    let rows = data
        .into_iter()
        .flat_map(|one| &one.latest_warning_and_error_logs)
        .enumerate()
        .map(|(at, one)| {
            let time = col().gap(2.0).child(quiet(look, when(&one.seen_at))).child(
                text(one.level.clone()).font(TINY).color(
                    if one.level.eq_ignore_ascii_case("error") {
                        look.failed
                    } else {
                        look.waiting
                    },
                ),
            );
            let span = col()
                .w_full()
                .gap(2.0)
                .child(span_name(look, &one.span_name))
                .child(trace_id(look, &format!("log-{at}"), &one.trace_id));
            let message = long(
                look,
                main,
                format!("log-{at}"),
                &one.message,
                "Show full message",
            );
            (format!("log-{at}"), vec![time, span, message])
        })
        .collect();
    let logs = table(
        look,
        "span-logs",
        &columns,
        rows,
        empty("Loading recent logs...", "No warnings or errors found."),
    );

    let columns: [Column; 5] = [
        ("Span", None),
        ("Count", Some(56.0)),
        ("Failures", Some(60.0)),
        ("Average", Some(72.0)),
        ("Max", Some(72.0)),
    ];
    let rows = data
        .into_iter()
        .flat_map(|one| &one.top_spans_by_count)
        .map(|one| {
            let row = vec![
                span_name(look, &one.name),
                words(look, counted(one.count)),
                words(look, counted(one.failure_count)),
                words(look, figures::duration(one.average_duration_ms)),
                words(look, figures::duration(one.max_duration_ms)),
            ];
            (one.name.clone(), row)
        })
        .collect();
    let top = table(
        look,
        "top-spans",
        &columns,
        rows,
        empty("Loading span names...", "No spans found."),
    );
    vec![
        section("section-latest", "Latest failures", latest),
        section("section-common", "Most common failures", common),
        section("section-slowest", "Slowest spans", slowest),
        section("section-logs", "Span logs", logs),
        section("section-top", "Top span names", top),
    ]
}

/// A trace id, short, with a button that copies the whole one.
fn trace_id(look: &Look, key: &str, id: &str) -> El {
    let whole = id.to_owned();
    row()
        .min_w(0.0)
        .gap(6.0)
        .items_center()
        // In a narrow column the id is cut, as in the web app; its help has all of it.
        .child(
            text(figures::short_trace(id))
                .font(TINY)
                .color(look.muted)
                .truncate()
                .min_w(0.0)
                .help(id.to_owned()),
        )
        .child(sign(
            look,
            format!("copy-{key}"),
            "Copy full trace ID".to_owned(),
            &icons::COPY,
            false,
            move |_, tx| tx.copy(whole.clone()),
        ))
}

/// The periods to choose from.
fn windows(
    look: &Look,
    key: &'static str,
    choices: &[(u64, u64); 4],
    chosen: u64,
    choose: fn(&mut Main, u64),
) -> El {
    let choices = choices.iter().map(|&(window, _)| {
        let words = figures::window_label(window);
        Choice::new(format!("{key}-{window}"), words, window == chosen).on_press(
            move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    choose(main, window);
                }
            },
        )
    });
    Segmented::new(key, "Process history period")
        .choices(choices)
        .build(look.paint())
}

/// Bars of a history. Each is `(what it says, heights of 100 and their colours)`.
fn chart(look: &Look, key: &str, head: String, bars: Vec<(String, Vec<(f64, Color)>)>) -> El {
    const HEIGHT: f32 = 72.0;
    let bars = bars.into_iter().enumerate().map(|(at, (said, heights))| {
        let columns = heights.into_iter().map(|(height, color)| {
            #[expect(clippy::cast_possible_truncation, reason = "a height on the screen")]
            let height = HEIGHT * height.min(100.0) as f32 / 100.0;
            el().grow(1.0).h(height).fill(color)
        });
        row()
            .key(format!("bar-{at}"))
            .role("img")
            .label(said.clone())
            .help(said)
            .grow(1.0)
            .h(HEIGHT)
            .gap(1.0)
            .items_end()
            .children(columns)
    });
    col()
        .key(key.to_owned())
        .px(14.0)
        .py(12.0)
        .gap(8.0)
        .child(text(head).font(TINY).color(look.muted).wrap())
        .child(row().gap(3.0).items_end().children(bars))
}

fn timeline_chart(look: &Look, buckets: &[Bucket]) -> El {
    let cpu = buckets
        .iter()
        .map(|one| one.avg_cpu_percent)
        .fold(1.0, f64::max);
    #[expect(clippy::cast_precision_loss, reason = "a size on the screen")]
    let io = buckets
        .iter()
        .map(|one| (one.io_read_bytes + one.io_write_bytes) as f64)
        .fold(1.0, f64::max);
    let head = format!(
        "CPU · I/O reads · I/O writes — peak CPU {cpu:.0}%, peak I/O {}",
        figures::bytes(io)
    );
    let bars = buckets
        .iter()
        .map(|one| {
            #[expect(clippy::cast_precision_loss, reason = "a size on the screen")]
            let (read, written) = (one.io_read_bytes as f64, one.io_write_bytes as f64);
            let said = format!(
                "CPU avg {}%, peak {}%, read {}, write {}",
                figures::cpu_percent(one.avg_cpu_percent),
                figures::cpu_percent(one.max_cpu_percent),
                figures::bytes(read),
                figures::bytes(written),
            );
            let heights = vec![
                (figures::bar(one.avg_cpu_percent, cpu, 2.0), look.text),
                (figures::bar(read, io, 1.0), look.muted),
                (figures::bar(written, io, 1.0), look.waiting),
            ];
            (said, heights)
        })
        .collect();
    chart(look, "timeline-chart", head, bars)
}

fn health_word(status: &str) -> &str {
    if status.is_empty() { "unknown" } else { status }
}

fn health_color(look: &Look, status: &str) -> Color {
    match status {
        "healthy" => look.done,
        "starting" | "degraded" => look.waiting,
        "stopped" => look.failed,
        _ => look.muted,
    }
}

fn monitor(look: &Look, main: &Main, now: Millis) -> El {
    let state = main.diagnostics();
    let snapshot = state.snapshot.as_ref();
    let unavailable = snapshot.and_then(Snapshot::unavailable);
    let mut actions = Vec::new();
    if let Some(one) = snapshot.filter(|_| unavailable.is_none()) {
        let status = health_word(&one.health.native.status);
        actions.push(
            text(format!("Native {status}"))
                .font(TINY)
                .color(health_color(look, status))
                .key("monitor-status"),
        );
    }
    let updated = snapshot.map_or_else(|| "Waiting for sample".to_owned(), |one| one.updated(now));
    actions.push(faint(look, "monitor-updated", updated));
    actions.push(sign(
        look,
        "refresh-telemetry".to_owned(),
        "Refresh telemetry snapshot".to_owned(),
        &icons::SYNC,
        false,
        |app, _| {
            if let Some(main) = app.main_mut() {
                main.refresh_telemetry();
            }
        },
    ));
    let sampled = match (unavailable, snapshot) {
        (Some(why), _) => format!("Unavailable. {why}"),
        (None, Some(one)) => figures::sampling(one.sample_interval_ms),
        (None, None) => "Sampling every ...".to_owned(),
    };
    let intro = col()
        .key("footprint")
        .gap(3.0)
        .child(text("System footprint").font(TITLE).color(look.text))
        .child(quiet(
            look,
            "Live native counters for the server, providers, terminals, desktop processes, and \
             the monitor itself.",
        ))
        .child(quiet(look, sampled));
    let measured = snapshot
        .filter(|_| unavailable.is_none())
        .map(|one| &one.groups.all);
    let pending = if unavailable.is_none() { "..." } else { "-" };
    let value = |of: &dyn Fn(&Aggregate) -> String| measured.map_or_else(|| pending.to_owned(), of);
    let detail = |of: &dyn Fn(&Aggregate) -> String| measured.map_or_else(String::new, of);
    #[expect(clippy::cast_precision_loss, reason = "a size or a time on the screen")]
    let size = |bytes: u64| figures::bytes(bytes as f64);
    #[expect(clippy::cast_precision_loss, reason = "a time on the screen")]
    let spent = |milliseconds: u64| figures::cpu_time(milliseconds as f64 / 1_000.0);
    let speed = snapshot.and_then(|one| one.speed_limit_percent);
    let speed_words = match (snapshot, speed) {
        (Some(_), Some(speed)) => format!("{}%", figures::to_fixed(speed, 0)),
        (Some(_), None) => "-".to_owned(),
        (None, _) => "...".to_owned(),
    };
    let thermal = snapshot
        .map(|one| one.power.thermal_state.as_str())
        .filter(|state| !state.is_empty() && *state != "unknown")
        .map_or_else(String::new, |state| format!("{state} thermal state"));
    let tiles = col()
        .key("footprint-tiles")
        .gap(8.0)
        .child(
            beside()
                .child(tile(
                    look,
                    "current-cpu",
                    "Current CPU",
                    value(&|one| format!("{}%", figures::cpu_percent(one.current_cpu_percent))),
                    detail(&|one| format!("{} observed CPU time", spent(one.cpu_time_ms))),
                    "",
                ))
                .child(tile(
                    look,
                    "resident-memory",
                    "Resident memory",
                    value(&|one| size(one.current_rss_bytes)),
                    detail(&|one| format!("{} combined process peaks", size(one.peak_rss_bytes))),
                    "",
                ))
                .child(tile(
                    look,
                    "process-count",
                    "Process count",
                    value(&|one| one.process_count.to_string()),
                    detail(&|one| {
                        let start = if one.process_starts == 1 {
                            "start"
                        } else {
                            "starts"
                        };
                        let exit = if one.process_exits == 1 {
                            "exit"
                        } else {
                            "exits"
                        };
                        format!(
                            "{} {start}, {} {exit}",
                            one.process_starts, one.process_exits
                        )
                    }),
                    "",
                )),
        )
        .child(
            beside()
                .child(tile(
                    look,
                    "read-rate",
                    "Read throughput",
                    value(&|one| figures::rate(one.io_read_bytes_per_second)),
                    detail(&|one| format!("{} observed", size(one.io_read_bytes))),
                    "",
                ))
                .child(tile(
                    look,
                    "write-rate",
                    "Write throughput",
                    value(&|one| figures::rate(one.io_write_bytes_per_second)),
                    detail(&|one| format!("{} observed", size(one.io_write_bytes))),
                    "",
                ))
                .child(tile(
                    look,
                    "speed-limit",
                    "CPU speed limit",
                    speed_words,
                    thermal,
                    "",
                )),
        );
    let mut body = vec![intro, tiles];
    if let Some(why) = &state.live_error {
        body.push(note(look, "telemetry-error", why));
    }
    if let Some(one) = snapshot.filter(|_| unavailable.is_none()) {
        let groups = [
            ("Backend + agents", &one.groups.backend),
            ("Desktop", &one.groups.electron),
            ("Monitor overhead", &one.groups.monitor),
        ];
        let groups = groups.into_iter().map(|(name, one)| {
            let processes = if one.process_count == 1 {
                "process"
            } else {
                "processes"
            };
            tile(
                look,
                name,
                &format!("{name} · {} {processes}", one.process_count),
                format!(
                    "CPU {}% · {}",
                    figures::cpu_percent(one.current_cpu_percent),
                    size(one.current_rss_bytes)
                ),
                format!(
                    "Read {} · Write {}",
                    figures::rate(one.io_read_bytes_per_second),
                    figures::rate(one.io_write_bytes_per_second)
                ),
                "",
            )
        });
        body.push(beside().key("groups").children(groups));
    }
    headed(look, "resource-monitor", "Resource monitor", actions, body)
}

/// A name at the left and its value at the right.
fn detail_row(look: &Look, key: &str, name: &str, value: String, color: Color) -> El {
    row()
        .key(key.to_owned())
        .role("group")
        .label(format!("{name}: {value}"))
        .px(16.0)
        .py(8.0)
        .gap(16.0)
        .items_center()
        .child(
            col()
                .grow(1.0)
                .child(text(name.to_owned()).font(SMALL).color(look.muted)),
        )
        .child(text(value).font(SMALL).color(color))
}

fn health_source(look: &Look, key: &str, name: &str, source: &Source) -> El {
    let why = source.last_error.as_deref();
    let in_browser =
        source.status == "unavailable" && why.is_some_and(|why| why.contains("'web' mode"));
    let (badge, about) = if in_browser {
        (
            "Desktop only".to_owned(),
            "Available when this page runs inside the desktop app.".to_owned(),
        )
    } else if source.status == "unavailable" {
        ("Unavailable".to_owned(), String::new())
    } else {
        (
            health_word(&source.status).to_owned(),
            why.unwrap_or("No reported errors").to_owned(),
        )
    };
    let color = if in_browser {
        look.muted
    } else {
        health_color(look, &source.status)
    };
    let held = row()
        .key(key.to_owned())
        .role("group")
        .label(format!("{name}: {badge}"))
        .px(16.0)
        .py(8.0)
        .gap(16.0)
        .items_center()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(text(name.to_owned()).font(SMALL).color(look.text))
                .child(quiet(look, about)),
        )
        .child(text(badge).font(SMALL).color(color));
    match why {
        Some(why) if source.status == "unavailable" => held.help(why.to_owned()),
        _ => held,
    }
}

fn host(look: &Look, main: &Main) -> El {
    let state = main.diagnostics();
    let snapshot = state.snapshot.as_ref();
    let status = snapshot.map(|one| one.health.native.status.as_str());
    let actions = telemetry::may_retry(status, state.live_error.is_some()).then(|| {
        let allowed = matches!(
            main.diagnostics_access(),
            Some(Ok(access)) if access.maintain
        );
        button(
            look,
            "retry-monitor".to_owned(),
            "Retry monitor",
            state.retrying || !allowed,
            Main::retry_monitor,
        )
    });
    let mut body = Vec::new();
    match snapshot.filter(|one| one.power.known()) {
        Some(one) => {
            let power = &one.power;
            let session = if power.suspended {
                "Suspended"
            } else {
                telemetry::state_words(&power.locked, "Locked", "Unlocked")
            };
            let idle = telemetry::state_words(&power.idle, "Idle", "Active");
            let idle = match power.idle_seconds {
                Some(seconds) => format!("{idle} · {}s", (seconds + 0.5).floor()),
                None => idle.to_owned(),
            };
            let hot = matches!(power.thermal_state.as_str(), "serious" | "critical");
            let rows = vec![
                detail_row(
                    look,
                    "power-source",
                    "Power source",
                    telemetry::state_words(&power.on_battery, "Battery", "External power")
                        .to_owned(),
                    look.text,
                ),
                detail_row(
                    look,
                    "low-power",
                    "Low power mode",
                    telemetry::state_words(&power.low_power_mode, "Enabled", "Disabled").to_owned(),
                    look.text,
                ),
                detail_row(look, "idle", "Idle", idle, look.text),
                detail_row(look, "session", "Session", session.to_owned(), look.text),
                detail_row(
                    look,
                    "thermal",
                    "Thermal",
                    power.thermal_state.clone(),
                    if hot { look.failed } else { look.text },
                ),
            ];
            body.push(card(look, rows).key("host-state"));
        }
        None => {
            let healthy = matches!(status, Some("healthy" | "degraded"));
            let words = if healthy {
                "Desktop host signals not connected. Power, idle, lock, and thermal state are \
                 supplied by the desktop host. Process telemetry remains fully active in this \
                 browser session."
            } else {
                "Desktop host signals not connected. Power, idle, lock, and thermal state are \
                 supplied by the desktop host."
            };
            body.push(note(look, "no-host-signals", words));
        }
    }
    match snapshot {
        Some(one) => {
            let health = &one.health;
            let down = one.unavailable().is_some();
            let shown = |value: String| if down { "-".to_owned() } else { value };
            let sidecar = format!(
                "{}{}",
                health.sidecar_version.as_deref().unwrap_or("-"),
                health
                    .sidecar_pid
                    .map_or_else(String::new, |pid| format!(" · PID {pid}")),
            );
            let inaccessible = if !down && health.inaccessible_process_count > 0 {
                look.waiting
            } else {
                look.text
            };
            let rows = vec![
                health_source(
                    look,
                    "health-native",
                    "Native process monitor",
                    &health.native,
                ),
                health_source(
                    look,
                    "health-desktop",
                    "Electron main process",
                    &health.desktop,
                ),
                detail_row(
                    look,
                    "collection-time",
                    "Collection time",
                    shown(figures::micros(health.collection_duration_micros)),
                    look.text,
                ),
                detail_row(
                    look,
                    "process-scan",
                    "Process scan",
                    shown(format!(
                        "{}/{} retained",
                        health.retained_process_count, health.scanned_process_count
                    )),
                    look.text,
                ),
                detail_row(
                    look,
                    "inaccessible",
                    "Inaccessible",
                    shown(health.inaccessible_process_count.to_string()),
                    inaccessible,
                ),
                detail_row(look, "sidecar", "Sidecar", sidecar, look.text),
                detail_row(
                    look,
                    "restarts",
                    "Restarts",
                    health.restart_count.to_string(),
                    look.text,
                ),
            ];
            body.push(card(look, rows).key("collection-health"));
        }
        None => body.push(note(look, "no-health", "Waiting for collector health.")),
    }
    headed(
        look,
        "host-collection",
        "Host & collection",
        actions.into_iter().collect(),
        body,
    )
}

/// Read above write.
fn pair(look: &Look, read: String, write: String) -> El {
    col()
        .items_end()
        .child(text(read).font(SMALL).color(look.text))
        .child(text(write).font(SMALL).color(look.muted))
}

fn timeline(look: &Look, main: &Main) -> El {
    let state = main.diagnostics();
    let history = &state.history;
    let unavailable = state.snapshot.as_ref().and_then(Snapshot::unavailable);
    let actions = vec![
        windows(
            look,
            "history-window",
            &figures::WINDOWS,
            main.history_window(),
            Main::set_history_window,
        ),
        sign(
            look,
            "refresh-history".to_owned(),
            "Refresh resource history".to_owned(),
            &icons::SYNC,
            history.pending,
            |app, _| {
                if let Some(main) = app.main_mut() {
                    main.ask_history();
                }
            },
        ),
    ];
    let data = history.data.as_ref();
    let kept = data.map_or(&[][..], |one| &one.top_processes);
    let mut body = Vec::new();
    if kept.is_empty() && unavailable.is_some() {
        body.push(note(look, "timeline-unavailable", "Unavailable"));
    } else {
        if let Some(why) = &history.error {
            body.push(note(look, "history-error", why));
        }
        if let Some(one) = data.filter(|one| !one.top_processes.is_empty()) {
            body.push(card(look, vec![timeline_chart(look, &one.buckets)]));
        }
        let columns: [Column; 5] = [
            ("Process", None),
            ("CPU time", Some(72.0)),
            ("Peak CPU", Some(68.0)),
            ("Peak mem", Some(76.0)),
            ("I/O", Some(76.0)),
        ];
        let rows = kept
            .iter()
            .map(|one| {
                let name = if one.name.is_empty() {
                    one.command.clone()
                } else {
                    one.name.clone()
                };
                let samples = if one.sample_count == 1 {
                    "sample"
                } else {
                    "samples"
                };
                let detail = format!(
                    "{} · PID {} · {} {samples}",
                    telemetry::category(&one.category),
                    one.identity.pid,
                    one.sample_count
                );
                #[expect(clippy::cast_precision_loss, reason = "figures on the screen")]
                let row = vec![
                    name_cell(look, 0, None, name, detail, &one.command),
                    words(look, figures::cpu_time(one.cpu_time_ms as f64 / 1_000.0)),
                    words(
                        look,
                        format!("{}%", figures::cpu_percent(one.max_cpu_percent)),
                    ),
                    words(look, figures::bytes(one.peak_rss_bytes as f64)),
                    pair(
                        look,
                        figures::bytes(one.io_read_bytes as f64),
                        figures::bytes(one.io_write_bytes as f64),
                    ),
                ];
                let id = format!("kept-{}-{}", one.identity.pid, one.identity.start_time_ms);
                (id, row)
            })
            .collect();
        if data.is_some() {
            body.push(table(
                look,
                "timeline-processes",
                &columns,
                rows,
                "No retained process samples in this window.",
            ));
        }
    }
    headed(
        look,
        "resource-timeline",
        "Resource timeline",
        actions,
        body,
    )
}

fn tree(look: &Look, main: &Main) -> El {
    let snapshot = main.diagnostics().snapshot.as_ref();
    let actions = snapshot.map(|one| {
        faint(
            look,
            "tree-count",
            format!("{} processes", one.processes.len()),
        )
    });
    let unavailable = snapshot.and_then(Snapshot::unavailable);
    let body = if unavailable.is_some() {
        note(look, "tree-unavailable", "Unavailable")
    } else {
        let columns: [Column; 6] = [
            ("Process", None),
            ("CPU", Some(52.0)),
            ("CPU time", Some(60.0)),
            ("Memory", Some(72.0)),
            ("I/O per sec", Some(80.0)),
            ("Signal", Some(108.0)),
        ];
        let folded = main.folded_tree();
        let rows = snapshot
            .map(|one| telemetry::visible(&one.processes, folded))
            .unwrap_or_default()
            .into_iter()
            .map(|one| tree_row(look, main, one))
            .collect();
        table(
            look,
            "process-tree",
            &columns,
            rows,
            "Waiting for the native process monitor.",
        )
    };
    headed(
        look,
        "live-tree",
        "Live process tree",
        actions.into_iter().collect(),
        vec![body],
    )
}

fn tree_row(look: &Look, main: &Main, one: &Process) -> (String, Vec<El>) {
    let identity = one.identity;
    let name = one.title();
    let folded = main.folded_tree().contains(&identity);
    let fold = (!one.child_pids.is_empty()).then(|| {
        let verb = if folded { "Expand" } else { "Collapse" };
        sign(
            look,
            format!("fold-tree-{}", identity.pid),
            format!("{verb} {name} {}", identity.pid),
            if folded {
                &icons::CHEVRON
            } else {
                &icons::CHEVRON_DOWN
            },
            false,
            move |app, _| {
                if let Some(main) = app.main_mut() {
                    main.fold_tree(identity);
                }
            },
        )
    });
    let detail = format!(
        "{} · PID {}",
        telemetry::category(&one.category),
        identity.pid
    );
    let command = if one.command.is_empty() {
        &one.name
    } else {
        &one.command
    };
    let act = if one.signalable() {
        signals(look, main, identity, &name, From::Tree)
    } else {
        el().size(1.0, 1.0)
    };
    #[expect(clippy::cast_precision_loss, reason = "figures on the screen")]
    let row = vec![
        name_cell(look, one.depth, fold, name.clone(), detail, command),
        words(look, format!("{}%", figures::cpu_percent(one.cpu_percent))),
        words(look, figures::cpu_time(one.cpu_time_ms as f64 / 1_000.0)),
        words(look, figures::bytes(one.resident_bytes as f64)),
        pair(
            look,
            figures::rate(one.io_read_bytes_per_second),
            figures::rate(one.io_write_bytes_per_second),
        ),
        act,
    ];
    (
        format!("tree-{}-{}", identity.pid, identity.start_time_ms),
        row,
    )
}

fn attribution(look: &Look, main: &Main) -> El {
    let snapshot = main.diagnostics().snapshot.as_ref();
    let columns: [Column; 5] = [
        ("Operation", None),
        ("Read", Some(80.0)),
        ("Write", Some(80.0)),
        ("Count", Some(56.0)),
        ("Time", Some(64.0)),
    ];
    let rows = snapshot
        .into_iter()
        .flat_map(|one| &one.attribution.entries)
        .map(|one| {
            let operation = col()
                .w_full()
                .gap(2.0)
                .child(words(look, one.operation.clone()))
                .child(quiet(look, one.component.clone()));
            #[expect(clippy::cast_precision_loss, reason = "figures on the screen")]
            let row = vec![
                operation,
                words(look, figures::bytes(one.logical_read_bytes as f64)),
                words(look, figures::bytes(one.logical_write_bytes as f64)),
                words(look, one.count.to_string()),
                words(
                    look,
                    format!("{}s", figures::seconds(one.duration_ms / 1_000.0)),
                ),
            ];
            (format!("{}:{}", one.component, one.operation), row)
        })
        .collect();
    let mut body = vec![note(
        look,
        "attribution-note",
        "Native counters identify which process is reading or writing. These application-level \
         counters identify known server operations so process spikes can be correlated with specific \
         persistence and logging paths.",
    )];
    if snapshot.is_some() {
        body.push(table(
            look,
            "attribution-table",
            &columns,
            rows,
            "No instrumented application I/O has been recorded yet.",
        ));
    }
    headed(
        look,
        "instrumented-io",
        "Instrumented application I/O",
        vec![faint(
            look,
            "logical-bytes",
            "Logical bytes by operation".to_owned(),
        )],
        body,
    )
}

/// The older monitor's history, when the native one is not there.
fn older(look: &Look, main: &Main, now: Millis) -> El {
    let query = &main.diagnostics().older;
    let data = query.data.as_ref();
    let unmeasured = data.map_or(query.error.is_some(), figures::OldHistory::unmeasured);
    let checked = figures::checked(data.map(|one| one.read_at.as_str()), now);
    let actions = [
        windows(
            look,
            "older-window",
            &figures::OLD_WINDOWS,
            main.older_window(),
            Main::set_older_window,
        ),
        faint(look, "older-checked", checked),
        sign(
            look,
            "refresh-older".to_owned(),
            "Refresh resource history".to_owned(),
            &icons::SYNC,
            query.pending,
            |app, _| {
                if let Some(main) = app.main_mut() {
                    main.ask_older();
                }
            },
        ),
    ];
    let total = |known: Option<String>| {
        if unmeasured {
            "-".to_owned()
        } else {
            known.unwrap_or_else(|| "...".to_owned())
        }
    };
    let waiting = || "...".to_owned();
    let tiles = beside()
        .child(tile(
            look,
            "older-cpu-time",
            "CPU Time",
            total(data.map(|one| figures::cpu_time(one.total_cpu_seconds_approx))),
            String::new(),
            "Approximate active CPU time for the server root process and its descendants \
             during the selected window. It grows only while sampled processes use CPU and older \
             samples leave as the window moves.",
        ))
        .child(tile(
            look,
            "older-samples",
            "Samples",
            data.map_or_else(waiting, |one| counted(one.retained_sample_count)),
            String::new(),
            "In-memory process samples retained by the server. The server samples only while \
             diagnostics is open, and this resets when the server restarts.",
        ))
        .child(tile(
            look,
            "older-interval",
            "Interval",
            data.map_or_else(waiting, |one| match one.sample_interval_ms {
                0 => "On demand".to_owned(),
                #[expect(clippy::cast_precision_loss, reason = "an interval")]
                interval => figures::duration(interval as f64),
            }),
            String::new(),
            "",
        ))
        .child(tile(
            look,
            "older-processes",
            "Processes",
            total(data.map(|one| counted(one.top_processes.len() as u64))),
            String::new(),
            "",
        ));
    let mut body = vec![tiles];
    let why = data
        .and_then(|one| one.error.as_ref())
        .map(|one| one.message.clone())
        .or_else(|| query.error.clone());
    if let Some(why) = why {
        // The live processes say their reason already; it is not said twice.
        let said = main
            .diagnostics()
            .processes
            .data
            .as_ref()
            .and_then(|one| one.error.as_ref())
            .is_some_and(|one| one.message == why);
        let why = if said { "Unavailable".to_owned() } else { why };
        body.push(note(look, "older-note", &why));
    }
    if !unmeasured {
        if let Some(one) = data.filter(|one| !one.top_processes.is_empty()) {
            body.push(card(look, vec![older_chart(look, one)]));
        }
        let columns: [Column; 5] = [
            ("Process", None),
            ("CPU time", Some(72.0)),
            ("Average", Some(68.0)),
            ("Peak", Some(60.0)),
            ("Max mem", Some(76.0)),
        ];
        let rows = data
            .map(|all| {
                all.top_processes
                    .iter()
                    .zip(all.indents())
                    .map(|(one, depth)| {
                        let name = figures::short_process_name(&one.command, one.name.as_deref());
                        let now = format!(
                            "Now {}% · {}",
                            figures::cpu_percent(one.current_cpu_percent),
                            one.command
                        );
                        #[expect(clippy::cast_precision_loss, reason = "a size on the screen")]
                        let memory = figures::bytes(one.max_rss_bytes as f64);
                        let row = vec![
                            name_cell(look, depth, None, name, format!("PID {}", one.pid), &now),
                            words(look, figures::cpu_time(one.cpu_seconds_approx)),
                            words(
                                look,
                                format!("{}%", figures::cpu_percent(one.avg_cpu_percent)),
                            ),
                            words(
                                look,
                                format!("{}%", figures::cpu_percent(one.max_cpu_percent)),
                            ),
                            words(look, memory),
                        ];
                        (one.process_key.clone(), row)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let empty = if data.is_none() && query.pending {
            "Collecting process resource samples..."
        } else {
            "No process resource samples found for this window."
        };
        body.push(table(look, "older-table", &columns, rows, empty));
    }
    // In a narrow window they go under the name together, so that the periods stay in one line.
    let actions = row().gap(8.0).items_center().children(actions);
    let head = head(look, "Resource history", vec![actions]).flex_wrap();
    under("resource-history", head, body)
}

fn older_chart(look: &Look, history: &figures::OldHistory) -> El {
    let max = history
        .buckets
        .iter()
        .map(|one| one.max_cpu_percent)
        .fold(1.0, f64::max);
    let bars = history
        .buckets
        .iter()
        .map(|one| {
            let said = format!(
                "Avg {}%, peak {}%",
                figures::cpu_percent(one.avg_cpu_percent),
                figures::cpu_percent(one.max_cpu_percent)
            );
            let height = |value: f64| (value / max * 100.0).max(2.0);
            let heights = vec![
                (height(one.avg_cpu_percent), look.text),
                (height(one.max_cpu_percent), look.muted),
            ];
            (said, heights)
        })
        .collect();
    let head = format!("CPU average & peak — scale: 0–{max:.0}%");
    chart(look, "older-chart", head, bars)
}

fn edited(app: &mut App, signal: Signal) -> &mut TextEdit {
    app.field(|main| Some(main.export_field_mut(signal)))
}

fn address(look: &Look, main: &Main, signal: Signal) -> El {
    let config = main.server_config().value();
    let settings = main.server_config().settings();
    let overridden = export::overridden(config, signal);
    let url = main.export_url(signal);
    let checking = main.may_check_export();
    let mut head = row().gap(8.0).items_center().child(
        col()
            .grow(1.0)
            .child(text(signal.label()).font(TITLE).color(look.text)),
    );
    let status = checking.then(|| export::status(&url, main.export_check(signal)));
    if let Some(one) = &overridden {
        head = head.child(text(one.words).font(TINY).color(look.muted));
    }
    let said = match (&status, &overridden) {
        (Some((words, detail, tone)), _) => Some((
            detail
                .as_ref()
                .map_or_else(|| words.clone(), |detail| format!("{words} · {detail}")),
            *tone,
        )),
        (None, Some(one)) => Some((one.words.to_owned(), Tone::Neutral)),
        (None, None) => None,
    };
    if let Some((words, tone)) = said {
        let color = match tone {
            Tone::Neutral => look.muted,
            Tone::Warning => look.waiting,
            Tone::Success => look.done,
            Tone::Danger => look.failed,
        };
        head = head.child(text(words).font(TINY).color(color));
    }
    let field = TextInput::new(main.export_field(signal))
        .label(signal.label())
        .placeholder(format!("http://localhost:4318/v1/{}", signal.word()))
        .width(None)
        .height(32.0)
        .text_style(SMALL)
        .disabled(!main.may_save_export())
        .on_change(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.export_typed(signal);
            }
        })
        .on_submit(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.save_export();
            }
        })
        .on_edit(move |app: &mut App| edited(app, signal))
        .build(&look.kit)
        .key(format!("otlp-{}", signal.word()))
        .on_key_preview(|app: &mut App, event: &KeyEvent, _: &mut Tx| {
            let Some(main) = app.main_mut() else {
                return false;
            };
            if event.key != Key::Escape || !main.export_changed() {
                return false;
            }
            main.discard_export();
            true
        });
    let check = checking.then(|| {
        let asking = main.export_check(signal) == Some(&export::Checked::Asking);
        button(
            look,
            format!("check-{}", signal.word()),
            "Check",
            !export::is_http(&url) || asking,
            move |main| main.check_address(signal),
        )
        .label(format!("Check {}", signal.label()))
    });
    let running = export::running_words(config, settings, signal).map(|words| quiet(look, words));
    col()
        .key(format!("address-{}", signal.word()))
        .px(16.0)
        .py(10.0)
        .gap(6.0)
        .child(head)
        .child(
            row()
                .gap(8.0)
                .items_center()
                .child(col().grow(1.0).min_w(0.0).child(field))
                .children(check),
        )
        .children(running)
}

fn export_form(look: &Look, main: &Main) -> El {
    let intro = col()
        .key("export-intro")
        .px(16.0)
        .py(10.0)
        .gap(4.0)
        .child(quiet(
            look,
            "Send traces, metrics, and logs to an OTLP HTTP receiver. Restart the server to \
             apply. Environment variables override these settings.",
        ));
    let denied = (!main.upkeep_may_write()).then(|| {
        let words = format!(
            "This connection lacks permission to change settings on {}.",
            main.machine_name()
        );
        quiet(look, words)
    });
    let intro = intro.children(denied);
    let mut rows = vec![intro];
    rows.extend(
        Signal::ALL
            .into_iter()
            .map(|signal| address(look, main, signal)),
    );
    let saving = main.diagnostics().saving;
    let idle = !main.export_changed() || !main.may_save_export();
    let foot = row()
        .key("export-foot")
        .px(16.0)
        .py(10.0)
        .gap(8.0)
        .items_center()
        .child(
            col().grow(1.0).child(
                text(main.diagnostics().saved.unwrap_or_default())
                    .font(TINY)
                    .color(look.muted),
            ),
        )
        .child(button(
            look,
            "export-cancel".to_owned(),
            "Cancel",
            idle,
            Main::discard_export,
        ))
        .child(button(
            look,
            "export-save".to_owned(),
            if saving { "Saving…" } else { "Save" },
            idle,
            Main::save_export,
        ));
    rows.push(foot);
    headed(
        look,
        "telemetry-export",
        "OpenTelemetry export",
        Vec::new(),
        vec![card(look, rows)],
    )
}

/// What is asked before a signal is sent.
fn question(look: &Look, main: &Main) -> El {
    let Some(asking) = main.asking_signal() else {
        return el();
    };
    let title = format!(
        "Send {} to {} (PID {})?",
        asking.signal, asking.name, asking.identity.pid
    );
    let about = if asking.signal == "SIGKILL" {
        "The process is ended at once; it cannot handle this signal. Whatever it was doing is \
         lost."
    } else {
        "The process is asked to stop, as by Ctrl+C. It may take a moment or refuse."
    };
    let cancel = Button::new("Cancel")
        .variant(Variant::Secondary)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.send_no_signal();
            }
        })
        .key("signal-cancel")
        .press_on_return()
        .autofocus();
    let go = Button::new(format!("Send {}", asking.signal))
        .variant(Variant::DestructiveOutline)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.confirm_signal(tx.clock(), tx.double_click_interval());
            }
        })
        .key("signal-confirm")
        .press_on_return();
    super::asked(
        look,
        "signal-question",
        title,
        vec![
            words(look, about),
            row().gap(8.0).justify_end().child(cancel).child(go),
        ],
        Main::signal_question_shown,
        Main::send_no_signal,
    )
}
