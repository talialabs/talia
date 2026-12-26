//! What the window draws while nobody touches it: nothing where nothing moves, and where a sign
//! moves that sign alone. (The whole of it, with a server and on a real Mac: `scripts/frames`.)

use std::sync::Arc;

use rune::Runtime;
use serde_json::json;
use talia_native::app::App;
use talia_native::scenes;
use talia_native_client::shell::{Section, ThreadRow, ThreadState};

use crate::forks::side_faults::{hear, side_scene};
use crate::window::main_of;
use crate::{scene, settle};

/// How the next step is drawn. True: a sign moves, and Rune can draw it alone. False: nothing
/// moves. Else why a whole frame is needed.
pub(crate) fn step(runtime: &mut Runtime<App>) -> Result<bool, &'static str> {
    match runtime.loop_step_checked_headless(0.1) {
        // Rune asks for a timer after it found that it can draw all that moves. In a scene one is
        // always due: its clock stands at a day that is over.
        Ok(_) | Err("timer due") => Ok(true),
        Err("no loop") => Ok(false),
        Err(why) => Err(why),
    }
}

/// The scene once what comes into it has come: the pill over the message field fades in, for a
/// fifth of a second and never again. A sign goes on after that.
fn arrived(name: &str) -> Runtime<App> {
    crate::still::forget();
    let mut runtime = scene(name);
    for _ in 0..5 {
        runtime.frame(0.1);
    }
    runtime
}

/// How many of the next thirty steps a sign moves in.
fn moves(runtime: &mut Runtime<App>) -> Result<usize, &'static str> {
    let steps: Result<Vec<bool>, _> = (0..30).map(|_| step(runtime)).collect();
    Ok(steps?.into_iter().filter(|moves| *moves).count())
}

#[test]
fn a_sign_of_work_is_drawn_alone_and_rests_while_the_user_is_in_another_app() {
    for name in ["marks", "short-list"] {
        let mut runtime = arrived(name);
        assert_eq!(moves(&mut runtime), Ok(30), "{name}");
        runtime.window_focus(false);
        settle(&mut runtime);
        assert_eq!(moves(&mut runtime), Ok(0), "{name}, away");
        runtime.window_focus(true);
        settle(&mut runtime);
        assert_eq!(moves(&mut runtime), Ok(30), "{name}, back");
    }
}

/// Every screen that is kept as a picture. One that moves for as long as it is there moves by steps
/// that Rune draws alone.
#[test]
fn no_screen_needs_whole_frames_for_a_sign() {
    let mut found = Vec::new();
    for (name, _) in scenes::ALL {
        let mut runtime = arrived(name);
        step(&mut runtime).ok();
        if let Err(why) = step(&mut runtime) {
            found.push(format!("{name}: {why}"));
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

/// "Working for 12s" in a side chat goes on while the thread beside it rests.
#[test]
fn a_side_chat_at_work_counts_its_seconds() {
    let mut runtime = side_scene("tools");
    assert!(!main_of(&runtime).counts_beside());
    hear(&mut runtime, &[], &json!([]));
    assert!(main_of(&runtime).counts_beside());
}

/// Whether each sign of work in the list moves, by its height in the window.
fn signs(runtime: &Runtime<App>) -> Vec<(f32, bool)> {
    let elements = runtime.elements().into_iter();
    let signs = elements.filter(|one| one.path.contains("/sidebar/"));
    signs
        .filter_map(|one| {
            let moves = one.path.ends_with("/pulses");
            (moves || one.path.ends_with("/rests")).then_some((one.rect[1], moves))
        })
        .collect()
}

/// A list builds some rows beyond its edges too, and a sign that moves there would have the whole
/// window drawn for something nobody sees.
#[test]
fn a_sign_out_of_sight_rests_until_it_is_scrolled_to() {
    let mut runtime = scene("tools");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let shell = Arc::make_mut(&mut view.shell);
        let like = shell.threads[0].clone();
        for at in 0..60 {
            let id = format!("busy-{at}");
            let mut row = ThreadRow::sample(&id, &id, &like.project, ThreadState::Working, like.at);
            row.project_id.clone_from(&like.project_id);
            row.section = Section::Active;
            shell.threads.push(Arc::new(row));
        }
        main.show_at_once(view);
    });
    settle(&mut runtime);
    let look = |runtime: &Runtime<App>| {
        let signs = signs(runtime);
        let bottom = talia_native::SIZE.1;
        for (y, moves) in &signs {
            assert!(!moves || (0.0..bottom).contains(y), "one moves at {y}");
            // The list ends above the foot of the sidebar and begins below its head.
            assert!(
                *moves || !(200.0..bottom - 200.0).contains(y),
                "one rests at {y}"
            );
        }
        let moving = signs.iter().filter(|(_, moves)| *moves).count();
        (moving, signs.len() - moving)
    };
    let (moving, resting) = look(&runtime);
    assert!(moving > 3 && resting > 0, "{moving} move, {resting} rest");
    for _ in 0..4 {
        runtime.wheel(100.0, 400.0, 450.0);
        settle(&mut runtime);
        let (moving, resting) = look(&runtime);
        assert!(moving > 3 && resting > 0, "{moving} move, {resting} rest");
    }
}
