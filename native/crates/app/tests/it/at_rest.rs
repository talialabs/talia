//! What the window draws while nobody touches it: nothing where nothing moves, and where a sign
//! moves that sign alone. (The whole of it, with a server and on a real Mac: `scripts/frames`.)

use rune::Runtime;
use serde_json::json;
use talia_native::app::App;
use talia_native::scenes;

use crate::forks::side_faults::{hear, side_scene};
use crate::window::main_of;
use crate::{scene, settle};

/// How the next step is drawn. True: a sign moves, and Rune can draw it alone. False: nothing
/// moves. Else why a whole frame is needed.
fn step(runtime: &mut Runtime<App>) -> Result<bool, &'static str> {
    match runtime.loop_step_checked_headless(0.1) {
        // Rune asks for a timer after it found that it can draw all that moves. In a scene one is
        // always due: its clock stands at a day that is over.
        Ok(_) | Err("timer due") => Ok(true),
        Err("no loop") => Ok(false),
        Err(why) => Err(why),
    }
}

/// How many of the next thirty steps a sign moves in.
fn moves(runtime: &mut Runtime<App>) -> Result<usize, &'static str> {
    let steps: Result<Vec<bool>, _> = (0..30).map(|_| step(runtime)).collect();
    Ok(steps?.into_iter().filter(|moves| *moves).count())
}

#[test]
fn a_sign_of_work_is_drawn_alone_and_rests_while_the_user_is_in_another_app() {
    for name in ["marks", "short-list"] {
        crate::still::forget();
        let mut runtime = scene(name);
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
        crate::still::forget();
        let mut runtime = scene(name);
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
    let mut runtime = side_scene("plain");
    assert!(!main_of(&runtime).counts_beside());
    hear(&mut runtime, &[], &json!([]));
    assert!(main_of(&runtime).counts_beside());
}
