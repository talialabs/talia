//! What the Dock is asked and what is made of its answers, with a script in place of the Mac's
//! `osascript`.

use std::path::Path;

use talia_native_client::dock_icon::{Dock, GIVEN_FROM, MADE_FROM, Seen};

use crate::snapshot::script;

fn seen(made: &[Option<i64>]) -> Seen {
    Seen {
        managed: false,
        kept: made.len(),
        made: made.to_vec(),
    }
}

#[test]
fn only_who_had_talia_before_the_letter_and_kept_that_one_has_the_old_icon() {
    let (before, after) = (Some(GIVEN_FROM - 1), Some(GIVEN_FROM));
    let (old, new) = (Some(MADE_FROM - 1), Some(MADE_FROM));
    assert!(seen(&[old]).is_old(before));
    // An entry that does not say what it was made for.
    assert!(seen(&[None]).is_old(before));
    assert!(seen(&[new, old]).is_old(before));
    // Put into the Dock anew, not kept in it, installed since, and not known.
    assert!(!seen(&[new]).is_old(before));
    assert!(!seen(&[]).is_old(before));
    assert!(!seen(&[old]).is_old(after));
    assert!(!seen(&[None]).is_old(after));
    assert!(!seen(&[old]).is_old(None));
    let managed = Seen {
        managed: true,
        ..seen(&[old])
    };
    assert!(!managed.is_old(before));
}

#[test]
fn the_dock_is_asked_of_this_app_and_its_answers_are_read() {
    let folder = tempfile::tempdir().expect("a folder");
    let asked = folder.path().join("asked");
    let body = format!(
        "cat > /dev/null\necho \"$@\" >> '{}'\ncase \"$4\" in\n\
         look) echo '{{\"managed\":false,\"kept\":2,\"made\":[5,null]}}' ;;\n\
         *) echo '{{\"done\":false,\"why\":\"not kept\"}}' ;;\nesac",
        asked.display()
    );
    let dock = Dock {
        osascript: script(folder.path(), "osascript", &body),
    };
    let app = Path::new("/Applications/My talia.app");
    assert_eq!(dock.look(app), Ok(seen(&[Some(5), None])));
    assert_eq!(dock.renew(app), Err("not kept".to_owned()));
    let asked = std::fs::read_to_string(asked).expect("asked");
    assert_eq!(
        asked,
        "-l JavaScript - look /Applications/My talia.app\n\
         -l JavaScript - renew /Applications/My talia.app\n"
    );
}
