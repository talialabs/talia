//! Scenes of a voice message's chip: in a message that was sent, and in the one being written.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::attached::File;
use talia_native_client::events::Author;
use talia_native_client::raw_audio::wav;
use talia_native_client::thread::{Item, Kind, Status};
use talia_native_client::{Action, Event};

use crate::app::{App, Main, Server};
use crate::dictation_scenes;

/// Two made-up seconds that swell and fade a few times.
#[expect(clippy::cast_precision_loss, reason = "a few thousand samples")]
pub(crate) fn sound() -> Vec<u8> {
    let samples: Vec<f32> = (0..32_000)
        .map(|at| {
            let part = at as f32 / 32_000.0;
            let loud = (part * 11.0).sin().abs() * (1.0 - part * 0.6);
            if at % 2 == 0 { loud } else { -loud }
        })
        .collect();
    wav(&samples)
}

/// Answers the newest call of `method`.
fn answer(main: &mut Main, method: &str, value: Value) {
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let number = actions.iter().rev().find_map(|action| match action {
        Action::Call { number, call } if call.method == method => Some(*number),
        _ => None,
    });
    if let Some(number) = number {
        let answer = Ok(value);
        main.heard(Event::Answered { number, answer });
    }
}

/// A sent message with a recording in the open thread.
fn was_sent(main: &mut Main) {
    let bytes = sound();
    let stored = json!({"type": "file", "id": "sent", "name": "recording-1700000000000.wav",
        "mimeType": "audio/wav", "sizeBytes": bytes.len()});
    let mut view = main.view.clone();
    let Some(mut thread) = view.thread.as_deref().cloned() else {
        return;
    };
    let kind = Kind::User {
        text: "Hear how the lamp hums.".into(),
        attachments: vec![stored],
        context: Value::Null,
        retried: false,
        steer: None,
        author: Author::You,
        fresh: false,
        script: None,
        switch: None,
    };
    let mut items = thread.items.to_vec();
    items.push(Arc::new(Item {
        id: "heard".into(),
        run: Some("r-heard".into()),
        status: Status::Done,
        ending: None,
        started: Some(crate::scenes::NOW - 40_000),
        completed: Some(crate::scenes::NOW - 30_000),
        kind,
        message: None,
    }));
    thread.items = items.into();
    view.thread = Some(Arc::new(thread));
    main.show_at_once(view);

    main.want_sound("sent");
    answer(
        main,
        "assets.createUrl",
        json!({"relativeUrl": "/api/assets/t/sound"}),
    );
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let fetch = actions.iter().rev().find_map(|action| match action {
        Action::Fetch { number, .. } => Some(*number),
        _ => None,
    });
    if let Some(number) = fetch {
        let file = Ok(File {
            bytes: bytes.into(),
            decoded: None,
        });
        main.heard(Event::Fetched { number, file });
    }
}

/// A recording the server has, in the message being written.
fn attached(main: &mut Main) {
    let Some(thread) = main.thread_id().map(str::to_owned) else {
        return;
    };
    main.attach_file_to(&thread, "recording-1700000000001.wav", sound());
    answer(
        main,
        "attachments.createUploadUrl",
        json!({"attachmentId": "a1", "relativeUrl": "/api/attachments/upload/t.s"}),
    );
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let upload = actions.iter().rev().find_map(|action| match action {
        Action::Upload { number, .. } => Some(*number),
        _ => None,
    });
    if let Some(number) = upload {
        let answer = Ok(Value::Null);
        main.heard(Event::Answered { number, answer });
    }
}

pub(crate) fn chips(app: &mut App, dark: bool) {
    dictation_scenes::ready(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    was_sent(main);
    attached(main);
}
