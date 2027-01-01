//! Reading aloud in made-up states, for pictures and tests. The speaker is made up too: it makes
//! no sound, and keeps what it was told to do.

use std::cell::RefCell;
use std::rc::Rc;

use rune::Waker;
use serde_json::{Value, json};
use talia_native_client::read_aloud::{
    Ask, Catalog, Heard, Level, Provider, Recording, Settings, Speed, Timings, Word,
};
use talia_native_client::thread::ThreadView;
use talia_native_client::{Action, Event};

use crate::app::settings::Page;
use crate::app::{App, Main, Server};
use crate::scenes;
use crate::speaker::{Playing, Speaker};

/// What the made-up speaker was told, and what it says has ended.
#[derive(Default)]
pub struct Told {
    pub log: RefCell<Vec<String>>,
    /// What is heard now ends, at the next look.
    pub done: RefCell<Option<Result<(), String>>>,
    /// The byte of the word a system voice is at.
    pub word: std::cell::Cell<Option<usize>>,
    /// The seconds the player has given out.
    pub heard: std::cell::Cell<f32>,
}

impl Told {
    fn say(&self, what: impl Into<String>) {
        self.log.borrow_mut().push(what.into());
    }
}

struct Standin(Rc<Told>);

struct Made {
    told: Rc<Told>,
    /// A recording takes another speed on its way; a system voice does not.
    recorded: bool,
}

impl Playing for Made {
    fn play(&mut self) {
        self.told.say("play");
    }

    fn pause(&mut self) {
        self.told.say("pause");
    }

    fn set_rate(&mut self, rate: f32) -> bool {
        if self.recorded {
            self.told.say(format!("rate {rate}"));
        }
        self.recorded
    }

    fn ended(&mut self) -> Option<Result<(), String>> {
        self.told.done.take()
    }

    fn word(&self) -> Option<usize> {
        self.told.word.get()
    }

    fn heard(&self) -> f32 {
        self.told.heard.get()
    }
}

impl Drop for Made {
    fn drop(&mut self) {
        self.told.say("silent");
    }
}

impl Speaker for Standin {
    fn recording(
        &self,
        mp3: &[u8],
        rate: f32,
        _: Option<Waker>,
    ) -> Result<Box<dyn Playing>, String> {
        let words = String::from_utf8_lossy(mp3).into_owned();
        self.0.say(format!("recording {words} at {rate}"));
        Ok(Box::new(Made {
            told: Rc::clone(&self.0),
            recorded: true,
        }))
    }

    fn voice(
        &self,
        text: &str,
        settings: &Settings,
        _: Option<Waker>,
    ) -> Result<Box<dyn Playing>, String> {
        self.0.say(format!("say {text} at {}", settings.speed));
        Ok(Box::new(Made {
            told: Rc::clone(&self.0),
            recorded: false,
        }))
    }

    fn voices(&self) -> Vec<(String, String)> {
        let voice = |id: &str, name: &str| (id.to_owned(), name.to_owned());
        vec![voice("ada", "Ada (en-GB)"), voice("bo", "Bo (en-US)")]
    }
}

#[must_use]
pub fn speaker(told: &Rc<Told>) -> Rc<dyn Speaker> {
    Rc::new(Standin(Rc::clone(told)))
}

/// What the app has asked of reading aloud, the newest last.
#[must_use]
pub fn asked(main: &Main) -> Vec<&Ask> {
    let Server::Scripted(actions) = &main.server else {
        return Vec::new();
    };
    actions
        .iter()
        .filter_map(|action| match action {
            Action::ReadAloud(ask) => Some(ask),
            _ => None,
        })
        .collect()
}

/// The answer to the newest question for speech: `words` stand for the recording.
pub fn recorded(main: &mut Main, answer: Result<&str, &str>) {
    let number = asked(main).iter().rev().find_map(|ask| match ask {
        Ask::Make { number, .. } => Some(*number),
        _ => None,
    });
    let answer = answer.map(|words| Recording {
        mp3: words.as_bytes().into(),
        made_at: Speed::of(1.0),
    });
    if let Some(number) = number {
        let heard = Heard::Recording(answer.map_err(str::to_owned));
        main.heard(Event::ReadAloud { number, heard });
    }
}

/// The server's timings of the newest piece that was asked for: its words as places in the text
/// with the second each starts, and its loudness every tenth of a second.
pub fn timed(main: &mut Main, words: &[(usize, usize, f32)], levels: &[f32]) {
    let number = asked(main).iter().rev().find_map(|ask| match ask {
        Ask::Make { number, .. } => Some(*number),
        _ => None,
    });
    let words = words.iter().map(|&(start, end, start_seconds)| Word {
        start,
        end,
        start_seconds,
        end_seconds: start_seconds,
    });
    #[expect(clippy::cast_precision_loss, reason = "a few levels")]
    let levels = levels.iter().enumerate().map(|(at, &level)| Level {
        seconds: at as f32 / 10.0,
        level,
    });
    let timings = Timings {
        words: words.collect(),
        levels: levels.collect(),
        done: true,
        duration_seconds: None,
    };
    if let Some(number) = number {
        let heard = Heard::Timings(timings);
        main.heard(Event::ReadAloud { number, heard });
    }
}

/// The words for the formulas that were asked for last.
pub fn worded(main: &mut Main, words: &[&str]) {
    let number = asked(main).iter().rev().find_map(|ask| match ask {
        Ask::Formulas { number, .. } => Some(*number),
        _ => None,
    });
    if let Some(number) = number {
        let words = words.iter().map(|one| Some((*one).to_owned())).collect();
        let heard = Heard::Formulas(words);
        main.heard(Event::ReadAloud { number, heard });
    }
}

/// The thread of the pictures: a question and its answer.
#[must_use]
pub fn thread(answer: &str) -> ThreadView {
    let items = vec![
        scenes::user("asked", "r1", "What changed?"),
        scenes::answer("answer", "r1", answer),
    ];
    scenes::thread_of(items, &[])
}

/// That thread, with a speaker and a provider chosen.
pub fn ready(app: &mut App, dark: bool, told: &Rc<Told>, provider: Provider, answer: &str) {
    scenes::show(app, dark, thread(answer));
    let Some(main) = app.main_mut() else {
        return;
    };
    let settings = Settings {
        provider,
        ..Settings::default()
    };
    main.read_aloud.set_up(Some(speaker(told)), settings);
    main.refold_all();
}

const ANSWER: &str = "The signal now starts **at once**. I removed the wait in `signal.rs:12`.";

pub fn reading(app: &mut App, dark: bool) {
    let told = Rc::default();
    ready(app, dark, &told, Provider::Xai, ANSWER);
    let Some(main) = app.main_mut() else {
        return;
    };
    main.press_read_aloud("answer", ANSWER);
    recorded(main, Ok("speech"));
    // "at once" is being said.
    let words = [(0, 3, 0.0), (4, 10, 0.3), (22, 24, 1.0)];
    timed(main, &words, &[0.2; 20]);
    told.heard.set(1.1);
}

pub fn settings(app: &mut App, dark: bool) {
    page(app, dark, &Value::Null);
}

/// The page of a server with this model for the times of words.
fn page(app: &mut App, dark: bool, timing: &Value) {
    let told = Rc::default();
    ready(app, dark, &told, Provider::Xai, ANSWER);
    let Some(main) = app.main_mut() else {
        return;
    };
    main.open_settings(Page::Voice);
    let number = asked(main).iter().rev().find_map(|ask| match ask {
        Ask::Catalog { number, .. } => Some(*number),
        _ => None,
    });
    let catalog: Result<Catalog, _> = serde_json::from_value(json!({
        "defaultModel": "grok-tts",
        "models": [{
            "id": "grok-tts",
            "name": "Grok TTS",
            "voices": ["ara", "rex"],
            "voiceNames": {"ara": "Ara", "rex": "Rex"},
        }],
        "wordTimingModel": timing,
    }));
    if let Some(number) = number {
        let heard = Heard::Catalog(catalog.map_err(|error| error.to_string()));
        main.heard(Event::ReadAloud { number, heard });
    }
}

/// The question before answers are sent to a provider.
pub(crate) fn consent(app: &mut App, dark: bool) {
    settings(app, dark);
    if let Some(main) = app.main_mut() {
        main.confirm_reader(Some(Provider::Xai));
    }
}

/// The question before the word timing model is deleted.
pub(crate) fn timing_goes(app: &mut App, dark: bool) {
    let timing = json!({"state": "installed", "size": 205_171_744, "downloaded": 0});
    page(app, dark, &timing);
    if let Some(main) = app.main_mut() {
        main.may_write(Some(true));
        main.ask_delete_word_timing(true);
    }
}
