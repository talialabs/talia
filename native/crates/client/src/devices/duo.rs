//! The iPhone Duo's hinge and stands (the web app's `device/duoControl.ts`): what its screen says
//! of them, what the buttons ask, and the one command that may be under way and the one waiting.

use serde_json::{Value, json};

use super::input::Orientation;

/// How the phone is held or stands, as `hingePose` says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pose {
    Closed,
    Book,
    Open,
    Laptop,
    Tent,
}

impl Pose {
    fn read(word: &str) -> Option<Self> {
        Some(match word {
            "closed" => Self::Closed,
            "book" => Self::Book,
            "open" => Self::Open,
            "laptop" => Self::Laptop,
            "tent" => Self::Tent,
            _ => return None,
        })
    }

    fn wire(self) -> &'static str {
        match self {
            Self::Closed => "closed",
            Self::Book => "book",
            Self::Open => "open",
            Self::Laptop => "laptop",
            Self::Tent => "tent",
        }
    }
}

/// The fields of a screen that folds.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Hinge {
    /// The cover's screen is 1.
    pub screen: Option<u64>,
    pub angle: Option<f64>,
    pub pose: Option<Pose>,
}

impl Hinge {
    /// `None` for a screen that does not say it has a hinge angle.
    #[must_use]
    pub fn read(value: &Value) -> Option<Self> {
        (value["supportsHingeAngle"] == true).then(|| Self {
            screen: value["screenId"].as_u64(),
            angle: value["hingeAngle"].as_f64(),
            pose: value["hingePose"].as_str().and_then(Pose::read),
        })
    }

    fn cover(self) -> bool {
        self.screen == Some(1)
    }
}

/// Closed, half open or open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Closed,
    Half,
    Open,
}

/// `duoFoldState`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct State {
    pub shape: Shape,
    pub stand: bool,
    pub vertical: bool,
    /// The screen's orientation says how the phone is held: not so while a fold hands over.
    pub settled: bool,
}

#[must_use]
pub fn state(hinge: Hinge, orientation: Orientation) -> State {
    let angle = hinge
        .angle
        .unwrap_or(if hinge.cover() { 0.0 } else { 180.0 });
    let closed = angle <= 0.0;
    let landscape = matches!(
        orientation,
        Orientation::LandscapeLeft | Orientation::LandscapeRight
    );
    State {
        shape: if closed {
            Shape::Closed
        } else if angle >= 180.0 {
            Shape::Open
        } else {
            Shape::Half
        },
        stand: matches!(hinge.pose, Some(Pose::Laptop | Pose::Tent)),
        // The inner panel is mounted a quarter turn from the cover.
        vertical: hinge.cover() != landscape,
        settled: hinge.cover() == closed,
    }
}

/// `duoHoldOrientation`: what holds the phone this way up on the screen that shows.
#[must_use]
pub fn hold(vertical: bool, hinge: Hinge) -> Orientation {
    match (hinge.cover(), vertical) {
        (true, true) => Orientation::Portrait,
        (true, false) | (false, true) => Orientation::LandscapeLeft,
        (false, false) => Orientation::UpsideDown,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// The hinge, in degrees.
    Angle(u16),
    Pose(Pose),
    Orientation(Orientation),
}

/// One command is under way at a time, and the last of those asked meanwhile waits.
#[derive(Debug, Default)]
pub struct Control {
    active: Option<(u64, Command)>,
    queued: Option<Command>,
    pub error: Option<String>,
}

impl Control {
    #[must_use]
    pub fn pending(&self) -> bool {
        self.active.is_some()
    }

    /// What was asked for last and is not done.
    #[must_use]
    pub fn requested(&self) -> Option<Command> {
        self.queued.or(self.active.map(|(_, command)| command))
    }

    /// The number of the command under way, for its timeout.
    #[must_use]
    pub fn number(&self) -> Option<u64> {
        self.active.map(|(number, _)| number)
    }

    pub fn ask(&mut self, command: Command) {
        self.queued = Some(command);
        self.error = None;
    }

    /// The message of the next command, once none is under way. `number` is its request id.
    pub fn send(&mut self, number: u64) -> Option<String> {
        if self.active.is_some() {
            return None;
        }
        let command = self.queued.take()?;
        self.active = Some((number, command));
        Some(message(number, command))
    }

    /// serve-sim's answer to a command.
    pub fn answered(&mut self, reply: &Value) {
        if self.number().is_none() || reply["requestId"].as_u64() != self.number() {
            return;
        }
        if reply["ok"] == true {
            self.active = None;
        } else {
            let why = reply["error"].as_str();
            self.failed(why.unwrap_or("Device control failed. Its position is unknown."));
        }
    }

    /// A turn is answered by the screen that the simulator sends after it.
    pub fn screen_came(&mut self) {
        if matches!(self.active, Some((_, Command::Orientation(_)))) {
            self.active = None;
        }
    }

    pub fn failed(&mut self, why: &str) {
        self.active = None;
        self.queued = None;
        self.error = Some(why.to_owned());
    }
}

fn message(number: u64, command: Command) -> String {
    let asked = |command: Value| {
        let payload = json!({"requestId": number, "command": command});
        format!("\u{10}{}", talia_json::stringify(&payload))
    };
    match command {
        Command::Angle(degrees) => asked(json!({"control": "angle", "value": degrees})),
        Command::Pose(pose) => asked(json!({"control": "pose", "value": pose.wire()})),
        Command::Orientation(to) => super::input::orientation(to),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn hinge(screen: u64, angle: f64) -> Hinge {
        Hinge {
            screen: Some(screen),
            angle: Some(angle),
            pose: None,
        }
    }

    #[test]
    fn the_fold_is_the_web_apps() {
        let at = state(hinge(3, 90.0), Orientation::LandscapeLeft);
        assert_eq!(
            (at.shape, at.vertical, at.settled),
            (Shape::Half, true, true)
        );
        let cover = state(hinge(1, 0.0), Orientation::Portrait);
        assert_eq!((cover.shape, cover.vertical), (Shape::Closed, true));
        assert!(!state(hinge(1, 90.0), Orientation::Portrait).settled);
        assert_eq!(hold(false, hinge(3, 180.0)), Orientation::UpsideDown);
        assert_eq!(hold(true, hinge(1, 0.0)), Orientation::Portrait);
        assert_eq!(Hinge::read(&json!({"screenId": 1})), None);
    }

    #[test]
    fn one_command_is_under_way_and_the_last_one_waits() {
        let mut control = Control::default();
        control.ask(Command::Angle(0));
        let first = control.send(1).expect("sent at once");
        assert_eq!(
            first,
            "\u{10}{\"requestId\":1,\"command\":{\"control\":\"angle\",\"value\":0}}"
        );
        control.ask(Command::Angle(90));
        control.ask(Command::Pose(Pose::Tent));
        assert_eq!(control.send(2), None);
        control.answered(&json!({"requestId": 7, "ok": true}));
        assert!(control.pending());
        control.answered(&json!({"requestId": 1, "ok": true}));
        assert!(control.send(2).expect("the last one").contains("tent"));
        control.answered(&json!({"requestId": 2, "ok": false}));
        assert!(control.error.is_some() && !control.pending());
    }
}
