//! What lies over the window ends every press on it: no scene has a drawn surface through which a
//! press goes on to what is under it. Nothing is pressed here; Rune says what a press would reach.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use rune::{Pick, Runtime};
use talia_native::app::App;
use talia_native::scenes;

use crate::{is_long, scene_in, settle, still};

const SIZES: [(f32, f32); 2] = [(1000.0, 700.0), (1280.0, 800.0)];
const STEP: usize = 5;
const STACK: usize = 32 << 20;

/// Whether one is the other or holds it.
fn within(outer: &str, inner: &str) -> bool {
    inner
        .strip_prefix(outer)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The keys of a path, without the numbers of rows.
fn name(path: &str) -> String {
    let keys: Vec<&str> = path
        .split('/')
        .filter(|part| !part.starts_with('#'))
        .collect();
    let name = keys[keys.len().saturating_sub(3)..].join("/");
    name.replace(|one: char| one.is_ascii_digit(), "")
}

/// What may let a press through, by a part of its path without digits, and why.
const MAY: [(&str, &str); 8] = [
    (
        "drag-overlay",
        "it follows a drag: nothing is pressed while it is there",
    ),
    (
        "/map-pull-hint",
        "the words beside a drawn plus, there only while the pointer holds it",
    ),
    (
        "overview-card",
        "display-only in the web app too (`TimelineMinimap.tsx`)",
    ),
    ("df.", "the columns of one row of a split diff"),
    ("snap-shot-details", "a part of the picture it stands on"),
    ("/well", "the sign of the switch's own row"),
    ("/device-stage", "the ground the device's screen stands on"),
    (
        "/dictation-words",
        "the live words stand in the message field, and a press on them is one into it",
    ),
];
/// What a press may always reach: it only ends there, or closes what is open.
const ENDS: [&str; 2] = ["scrim", "surface-shield"];

/// The card beside a thread lies over the round corner of its own pane, 12 points wide. The pane only
/// hears the press, as one in it does (`App::pressed_in`); a control of it there would be a fault.
fn own_pane_hears(over: &str, hit: &str) -> bool {
    let last = hit.rsplit('/').next().unwrap_or_default();
    over.ends_with("/details-column/details") && last.starts_with("pane:")
}

/// The cover over the list says what folders do while files are held over it, and the drag has the
/// pointer then. Only as long as Rune has the drag: a cover that stays after it is a gap. (On macOS
/// Rune still has it while a dropped file is being written; the next move takes the cover away.)
fn follows_files(runtime: &Runtime<App>, over: &str) -> bool {
    runtime.dragging_files() && over.ends_with("/folder-drop")
}

/// The box beside the pointer over a chart follows it, so it may not take the pointer from the strip
/// it is about, as in the web app (`UsageProviderChart.tsx`). The strips only hear where the pointer
/// is: a press on one does nothing.
fn follows_pointer(over: &str, hit: &str) -> bool {
    let over = over.rsplit('/').next().unwrap_or_default();
    let hit = hit.rsplit('/').next().unwrap_or_default();
    { over.strip_suffix("-tooltip") }
        .is_some_and(|chart| hit.starts_with(&format!("{chart}-column-")))
}

/// Every surface with a colour of its own over something that a press there reaches.
fn gaps(runtime: &Runtime<App>, size: (f32, f32)) -> BTreeMap<String, String> {
    let filled: BTreeMap<String, bool> = { runtime.elements().into_iter() }
        .map(|one| {
            (
                one.path.clone(),
                one.fill.a > 0.5 && one.opacity > 0.5 && !one.exiting,
            )
        })
        .collect();
    let mut found = BTreeMap::new();
    for y in (2..size.1 as usize).step_by(STEP) {
        for x in (2..size.0 as usize).step_by(STEP) {
            let (x, y) = (x as f32, y as f32);
            let Some(hit) = runtime.element_at_with(x, y, Pick::new().interactive(true)) else {
                continue;
            };
            if ENDS.iter().any(|end| hit.path().ends_with(end)) {
                continue;
            }
            for over in runtime.elements_at(x, y) {
                if within(over.path(), hit.path()) || within(hit.path(), over.path()) {
                    break;
                }
                let plain = over.path().replace(|one: char| one.is_ascii_digit(), "");
                if MAY.iter().any(|(part, _)| plain.contains(part))
                    || own_pane_hears(over.path(), hit.path())
                    || follows_files(runtime, over.path())
                    || follows_pointer(over.path(), hit.path())
                {
                    continue;
                }
                if filled.get(over.path()).copied().unwrap_or_default() {
                    let what =
                        format!("{} lets through to {}", name(over.path()), name(hit.path()));
                    found.entry(what).or_insert_with(|| format!("{x},{y}"));
                    break;
                }
            }
        }
    }
    found
}

/// The scene with files held over the list.
const COVERED: &str = "list-folder-over";

/// A folder from outside is held over the list's head.
fn hold_folder(runtime: &mut Runtime<App>) {
    runtime.drag_files(vec!["/Pharos".into()], Some((100.0, 26.0)));
}

#[test]
fn a_cover_that_stays_after_the_files_is_a_gap() {
    still::forget();
    let size = SIZES[0];
    let mut runtime = scene_in(COVERED, size, || scenes::NOW);
    settle(&mut runtime);
    let covered = |runtime: &Runtime<App>| {
        let gaps = gaps(runtime, size);
        gaps.keys().any(|what| what.contains("folder-drop"))
    };
    assert!(covered(&runtime), "nothing is dragged");
    hold_folder(&mut runtime);
    settle(&mut runtime);
    assert!(runtime.find("folder-drop").is_some());
    assert!(!covered(&runtime));
}

#[test]
fn no_surface_lets_a_press_through_to_what_is_under_it() {
    let next = &AtomicUsize::new(0);
    let screens: Vec<_> = { scenes::ALL.iter() }
        .map(|(screen, _)| *screen)
        .filter(|screen| !screen.ends_with("dark") && !is_long(screen))
        .collect();
    let workers = std::thread::available_parallelism().map_or(2, |all| all.get().min(4));
    let found: Vec<(String, String)> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..workers)
            .map(|_| {
                let work = || {
                    let mut found = Vec::new();
                    while let Some(screen) = screens.get(next.fetch_add(1, Ordering::Relaxed)) {
                        for size in SIZES {
                            still::forget();
                            let mut runtime = scene_in(screen, size, || scenes::NOW);
                            if *screen == COVERED {
                                hold_folder(&mut runtime);
                            }
                            settle(&mut runtime);
                            let gaps = gaps(&runtime, size).into_iter();
                            found.extend(gaps.map(|(what, at)| {
                                (what, format!("{screen} {}x{} at {at}", size.0, size.1))
                            }));
                        }
                    }
                    found
                };
                let thread = std::thread::Builder::new().stack_size(STACK);
                thread.spawn_scoped(scope, work).expect("a thread")
            })
            .collect();
        { threads.into_iter() }
            .flat_map(|thread| thread.join().expect("a sweep"))
            .collect()
    });
    let mut wrong: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (what, at) in found {
        wrong.entry(what).or_default().push(at);
    }
    let lines: Vec<String> = { wrong.iter() }
        .map(|(what, at)| format!("{what}: {} times, {}", at.len(), at[0]))
        .collect();
    assert!(lines.is_empty(), "{}:\n{}", lines.len(), lines.join("\n"));
}

/// The layer that closes a list reaches as far as the pane, and not as far as the pane is wide.
#[test]
fn a_press_beside_an_open_list_closes_it() {
    let size = (1280.0, 800.0);
    for (screen, list, scrim) in [
        ("diff-base", "diff-against-content", "diff-against-scrim"),
        ("issues-views", "views-menu", "views-scrim"),
        ("pulls-filter-labels", "pull-menu", "pull-scrim"),
    ] {
        still::forget();
        let mut runtime = scene_in(screen, size, || scenes::NOW);
        settle(&mut runtime);
        let there = |runtime: &Runtime<App>| {
            { runtime.elements().into_iter() }
                .any(|one| one.key.as_deref() == Some(list) && !one.exiting)
        };
        assert!(there(&runtime), "{screen}: the list is open");
        // At the window's right edge, below the lists.
        let (x, y) = (size.0 - 12.0, size.1 - 12.0);
        let hit = runtime.element_at_with(x, y, Pick::new().interactive(true));
        let hit = hit.map(|hit| hit.path().to_owned()).unwrap_or_default();
        assert!(hit.ends_with(scrim), "{screen}: a press reaches {hit}");
        runtime.pointer_move(x, y);
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        settle(&mut runtime);
        assert!(!there(&runtime), "{screen}: the list is closed");
    }
}
