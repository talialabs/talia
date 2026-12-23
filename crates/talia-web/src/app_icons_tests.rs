//! Against what upstream asked and answered for the same apps
//! (`tests/upstream/app-icons.mjs`), with `tests/fixtures/fake-mac.sh` as the
//! Mac's programs.

use std::os::unix::fs::symlink;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use talia_kernel::Env;
use talia_prims::SeededRandom;
use talia_prims::clock::ManualClock;
use talia_prims::uuid::Uuids;

use super::{App, AppIcons, Mac};
use crate::input::Fields;

const CASES: &str = include_str!("../tests/upstream/app-icons-cases.json");
const RECORDED: &str = include_str!("../tests/upstream/expected/app-icons.json");
const PROGRAMS: [&str; 4] = ["mdfind", "mdls", "plutil", "sips"];

fn env(clock: &ManualClock) -> Env {
    let clock = Arc::new(clock.clone());
    let uuids = Uuids::new(Arc::new(SeededRandom::from_text("icons")), clock.clone());
    Env {
        clock,
        uuids: Arc::new(uuids),
    }
}

fn write(path: &Path, content: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(path.parent().expect("in a folder"))?;
    std::fs::write(path, content)
}

fn app(value: &Value) -> App {
    App::of(&Fields::of(value).expect("an object")).expect("an app")
}

/// What the programs were asked, with the case's folder as `$ROOT`.
fn asked(programs: &Path, root: &str) -> Vec<Vec<String>> {
    let log = programs.join("asked");
    let text = std::fs::read_to_string(&log).unwrap_or_default();
    let _ = std::fs::remove_file(log);
    let mut calls: Vec<Vec<String>> = Vec::new();
    let mut call = Vec::new();
    for line in text.lines() {
        if line != "--end--" {
            call.push(line.replace(root, "$ROOT"));
            continue;
        }
        let mut call = std::mem::take(&mut call);
        if call.first().is_some_and(|program| program == "sips")
            && let Some(last) = call.last_mut()
        {
            "$TMP".clone_into(last);
        }
        calls.push(call);
    }
    calls
}

async fn case(one: &Value, recorded: &Value) -> std::io::Result<()> {
    let name = one["name"].as_str().expect("a name");
    let folder = tempfile::tempdir()?;
    let root = folder.path().canonicalize()?;
    let root_text = root.to_str().expect("a path").to_owned();
    let at = |text: &str| text.replace("$ROOT", &root_text);
    for (file, content) in one["files"].as_object().into_iter().flatten() {
        write(&root.join(file), content.as_str().unwrap_or_default())?;
    }
    for (link, target) in one["links"].as_object().into_iter().flatten() {
        let link = root.join(link);
        // A folder the case makes a link of is put aside first.
        if link.is_dir() {
            std::fs::remove_dir(&link)?;
        }
        std::fs::create_dir_all(link.parent().expect("in a folder"))?;
        symlink(at(target.as_str().expect("a target")), link)?;
    }
    let programs = root.join("programs");
    std::fs::create_dir_all(&programs)?;
    let fake = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/fake-mac.sh");
    let searches = !one["mdfind"].is_null() || one.get("mdfind").is_none();
    for program in PROGRAMS {
        if searches || program != "mdfind" {
            symlink(fake, programs.join(program))?;
        }
    }
    for (key, value) in one["plist"].as_object().into_iter().flatten() {
        write(
            &programs.join("plist").join(key),
            value.as_str().unwrap_or_default(),
        )?;
    }
    let found: String = one["mdfind"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|line| format!("{}\r\n", at(line.as_str().unwrap_or_default())))
        .collect();
    write(&programs.join("found"), &found)?;
    for (path, used) in one["mdls"].as_object().into_iter().flatten() {
        let file = path.rsplit('/').next().expect("a name");
        write(
            &programs.join("used").join(file),
            used.as_str().unwrap_or_default(),
        )?;
    }
    if one["sips"] == "nothing" {
        write(&programs.join("makes-nothing"), "")?;
    }

    let mac = (one.get("platform").is_none()).then(|| Mac {
        programs: programs.clone(),
        home: root.join("home"),
    });
    let pictures = root.join("caches/native-app-icons");
    let icons = AppIcons::new(mac, pictures.clone(), env(&ManualClock::default()));
    let wanted = app(&serde_json::from_str(&at(&one["app"].to_string()))?);

    for (ask, expected) in recorded["asks"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        let icon = icons.file(&wanted).await;
        let calls = asked(&programs, &root_text);
        assert_eq!(
            icon.is_some(),
            expected["icon"] == true,
            "{name}, ask {ask}"
        );
        if searches {
            assert_eq!(json!(calls), expected["commands"], "{name}, ask {ask}");
        } else if ask == 0 {
            // No `mdfind` to run: the failure upstream's case has. It is there
            // for the second ask, which must run it again.
            assert!(calls.is_empty(), "{name}");
            symlink(fake, programs.join("mdfind"))?;
        } else {
            assert_eq!(json!(calls), expected["commands"], "{name}, ask {ask}");
        }
        if let Some(icon) = icon {
            let source = at(expected["source"].as_str().expect("a source"));
            let bundle = &source[..source.find(".app/").expect("in a bundle") + 4];
            let version = expected["version"].as_str().expect("a version");
            let key: String = Sha256::digest(format!("{bundle}\0{version}\0{source}"))
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            assert_eq!(icon, pictures.join(format!("{key}-128.png")), "{name}");
            if one["forget"] == true {
                std::fs::remove_file(icon)?;
            }
        }
    }
    // Nothing half made is left.
    for entry in std::fs::read_dir(&pictures).into_iter().flatten() {
        let file = entry?.file_name();
        assert!(!file.to_string_lossy().starts_with('.'), "{name}: {file:?}");
    }
    Ok(())
}

#[tokio::test]
async fn icons_are_found_as_upstream_finds_them() -> std::io::Result<()> {
    let cases: Vec<Value> = serde_json::from_str(CASES)?;
    let recorded: Vec<Value> = serde_json::from_str(RECORDED)?;
    assert_eq!(cases.len(), recorded.len());
    for (one, recorded) in cases.iter().zip(&recorded) {
        assert_eq!(one["name"], recorded["name"]);
        case(one, recorded).await?;
    }
    Ok(())
}

#[tokio::test]
async fn an_answer_is_kept_for_an_hour() -> std::io::Result<()> {
    let folder = tempfile::tempdir()?;
    let programs = folder.path().to_owned();
    let fake = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/fake-mac.sh");
    symlink(fake, programs.join("mdfind"))?;
    let clock = ManualClock::default();
    let mac = Mac {
        programs: programs.clone(),
        home: programs.clone(),
    };
    let icons = AppIcons::new(Some(mac), programs.join("pictures"), env(&clock));
    let wanted = App::Id("com.example.none".to_owned());
    let mut searches = Vec::new();
    for wait in [0, 59, 2] {
        clock.advance(Duration::from_secs(wait * 60)).await;
        assert_eq!(icons.file(&wanted).await, None);
        searches.push(asked(&programs, "-").len());
    }
    assert_eq!(searches, [1, 0, 1]);
    Ok(())
}
