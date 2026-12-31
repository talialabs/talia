//! One message to several models: made-up data for its pictures.

use std::sync::Arc;

use serde_json::json;
use talia_native_client::{Action, Event, Refusal};

use crate::app::{App, Main, Server};
use crate::field::Menu;
use crate::scenes::{Scene, answer_call, tools};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("many-models", |app| {
        writing(app, false);
    }),
    ("many-models-dark", |app| {
        writing(app, true);
    }),
    ("many-list", |app| list(app, false)),
    ("many-list-dark", |app| list(app, true)),
    ("many-failed", |app| {
        failed(app, false);
    }),
    ("many-failed-dark", |app| {
        failed(app, true);
    }),
    ("many-held", |app| held(app, false)),
    ("many-held-dark", |app| held(app, true)),
    ("many-retry", |app| retry(app, false)),
    ("many-retry-dark", |app| retry(app, true)),
];

/// A new thread with two models chosen and its message written.
fn writing(app: &mut App, dark: bool) -> Option<&mut Main> {
    tools(app, dark);
    let main = app.main_mut()?;
    let mut config = crate::model_picker_scenes::config();
    config["environment"] = json!({"capabilities": {"requiredWorktreeBootstrap": true}});
    main.set_config(&config);
    let mut shell = (*main.view.shell).clone();
    for project in &mut shell.projects {
        let project = Arc::make_mut(project);
        let folder = project.title.to_lowercase().replace(' ', "-");
        project.workspace_root = format!("/home/keeper/code/{folder}");
    }
    let project = shell.projects.first()?.id.clone();
    main.view.shell = Arc::new(shell);
    main.new_thread_in(&project);
    let refs = json!({"isRepo": true, "refs": [{"name": "main", "current": true}]});
    answer_call(main, "vcs.listRefs", refs);
    main.choose_model("claudeAgent", "claude-sonnet-5-5");
    main.toggle_model("codex", "gpt-6");
    main.draft
        .replace_text("Why did the fog signal start a minute late?");
    Some(main)
}

fn list(app: &mut App, dark: bool) {
    if let Some(main) = writing(app, dark) {
        main.open_menu(Menu::Model);
    }
}

/// Presses send. The project has no commands of its own to ask about first.
fn send(main: &mut Main) {
    main.send(&mut rune::Tx::default());
    answer_call(main, "workspace.layoutCommands", json!({"commands": []}));
    // What the next frame does.
    main.send_approved(&mut rune::Tx::default());
}

/// Answers the launches from the first on: `None` for one that started.
fn answer(main: &mut Main, answers: &[Option<&str>]) {
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let numbers: Vec<u64> = actions
        .iter()
        .filter_map(|action| match action {
            Action::Call { number, call } if call.method == "orchestration.launchThread" => {
                Some(*number)
            }
            _ => None,
        })
        .collect();
    for (number, why) in numbers.into_iter().zip(answers) {
        let answer = match why {
            None => Ok(json!({})),
            // What the server gives for a launch that did not come about: its `message` is the text.
            Some(why) => Err(Refusal {
                tag: "OrchestrationV2ThreadLaunchError".to_owned(),
                text: (*why).to_owned(),
            }),
        };
        main.heard(Event::Answered { number, answer });
    }
}

fn failed(app: &mut App, dark: bool) -> Option<&mut Main> {
    let main = writing(app, dark)?;
    let why = "The worktree could not be made: the branch is locked.";
    send(main);
    answer(main, &[Some(why), Some(why)]);
    Some(main)
}

fn held(app: &mut App, dark: bool) {
    let Some(main) = writing(app, dark) else {
        return;
    };
    // The newer words are written before the answers come.
    send(main);
    main.draft.replace_text("And the lamp?");
    answer(main, &[Some("No room."), Some("No room.")]);
}

fn retry(app: &mut App, dark: bool) {
    let Some(main) = failed(app, dark) else {
        return;
    };
    // The first button of the message that has one is "Allow retry".
    for id in 1..10 {
        main.press_kept(id, 0);
        if main.asks_retry() {
            break;
        }
    }
}
