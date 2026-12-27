//! Marking a page that runs in this computer's web engine. The script in it is the one that the server
//! puts into the pages of its own browser (`pick_element.js`), and this does what the server does beside
//! it (`viewer/annotate.rs`): it takes the messages that a server's tab is sent and gives the same
//! answers, so whoever marks a page need not know where it runs.
//!
//! The script is in the page only while it is marked, in a world that the page's scripts do not reach.
//! What it reads is the page's words all the same.

use serde_json::{Value, json};

use super::{Act, Button, Mouse};
use crate::time::Millis;

const PICK_ELEMENT: &str = include_str!("../../../../../crates/talia-preview/data/pick_element.js");
const REACT_CONTEXT: &str =
    include_str!("../../../../../crates/talia-preview/data/react_context.js");
const REACT_GRAB: &str = include_str!("../../../../../crates/talia-preview/data/react_grab.js");

/// How long the page has to answer (`PICK_LIMIT`), and to say of which React components the marked
/// elements are.
const ANSWERS: Millis = 2_000;
const REACT: Millis = 2_000;
/// It gives what it has by then.
const REACT_ENDS: Millis = 1_700;
/// How long the page has to draw without what the pointer was over, before its picture is taken.
const CALM: Millis = 150;

/// The body of an asynchronous function, which returns a text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Script {
    pub number: u64,
    /// It runs where the page's own scripts do not reach, else among them.
    pub is_apart: bool,
    pub body: String,
}

/// What is to be done for it.
#[derive(Clone, Debug, PartialEq)]
pub enum Wants {
    /// [`Marker::answered`] is told what came of it.
    Run(Script),
    /// A message as the server's.
    Says(Value),
    /// All of what the page shows; [`Marker::pictured`] once it is there.
    Picture,
}

#[derive(Debug)]
enum Asked {
    Start,
    /// Only that the page is still the one that is marked.
    Is,
    Move,
    Wheel,
    Erase(Value),
    Rect(Value),
    State,
    Submit(Value),
    React,
}

#[derive(Debug)]
enum Then {
    /// The page says of what components its elements are.
    React,
    /// The picture is asked for then.
    Calm(Millis),
    /// It is given up then.
    Picture(Millis),
}

/// The marking of one page.
#[derive(Debug)]
pub struct Marker {
    next: u64,
    asked: Vec<(u64, Asked, Millis)>,
    /// Where the pointer went while the page still had to say something of the last place.
    moved: Option<Value>,
    /// Where the wheel stands, and how far it went on while the page still had a turn to make.
    wheeled: Option<((f64, f64), (f64, f64))>,
    submit: Option<(Value, Then)>,
    is_over: bool,
}

fn apart(number: u64, body: String) -> Script {
    Script {
        number,
        is_apart: true,
        body,
    }
}

/// A call of what [`Marker::begins`] left in the page. A page that went on has nothing of it.
fn call(op: &str, with: &Value) -> String {
    let op = Value::from(op);
    format!(
        "const pick = globalThis.__taliaMarks; return JSON.stringify(pick ? pick({op}, {with}) ?? null : {{gone: true}});"
    )
}

/// The page can come back as it was left.
fn start() -> String {
    format!(
        "const pick = globalThis.__taliaMarks = ({PICK_ELEMENT}\n);\
         const is = pick(\"start\");\
         addEventListener(\"pagehide\", () => pick(\"stop\"), {{ once: true }});\
         return JSON.stringify(is);"
    )
}

/// Wheels the innermost thing under the pointer that goes on in that direction, else the page. A page
/// hears no wheel of a script.
const SCROLL: &str = r#"
let at = document.elementFromPoint(x, y);
while (at?.shadowRoot?.elementFromPoint(x, y) && at.shadowRoot.elementFromPoint(x, y) !== at)
  at = at.shadowRoot.elementFromPoint(x, y);
const page = document.scrollingElement;
for (let one = at; one && one !== page; one = one.parentElement ?? one.getRootNode().host) {
  const style = getComputedStyle(one);
  const goes = (way) => way === "auto" || way === "scroll";
  const left = goes(style.overflowX) ? dx : 0, top = goes(style.overflowY) ? dy : 0;
  const was = [one.scrollLeft, one.scrollTop];
  if (left || top) one.scrollBy({ left, top, behavior: "instant" });
  if (was[0] !== one.scrollLeft || was[1] !== one.scrollTop) return "true";
}
page?.scrollBy({ left: dx, top: dy, behavior: "instant" });
return "true";
"#;

/// The page's own world meets the elements by events of this name, one for each.
fn reacts(name: &str, count: usize) -> String {
    let name = Value::from(name);
    format!(
        "const found = await new Promise((done) => {{\
           const nodes = [];\
           for (let at = 0; at < {count}; at++)\
             addEventListener({name} + at, (event) => {{ nodes[at] = event.composedPath()[0]; }},\
               {{ capture: true, once: true }});\
           addEventListener({name}, () => done(nodes), {{ capture: true, once: true }});\
         }});\n\
         {REACT_GRAB}\n\
         const context = ({REACT_CONTEXT}\n);\
         const all = [];\
         const each = async () => {{\
           for (let at = 0; at < {count}; at++)\
             try {{ all[at] = found[at] ? await context.call(found[at]) : null; }} catch {{ all[at] = null; }}\
         }};\
         await Promise.race([each(), new Promise((ends) => setTimeout(ends, {REACT_ENDS}))]);\
         return JSON.stringify(all);"
    )
}

fn names(name: &str, count: usize) -> String {
    let name = Value::from(name);
    format!(
        "const pick = globalThis.__taliaMarks;\
         for (let at = 0; pick && at < {count}; at++) {{\
           const node = pick(\"node\", at);\
           if (node instanceof Node) node.dispatchEvent(new Event({name} + at, {{ composed: true }}));\
         }}\
         dispatchEvent(new Event({name}));\
         return \"true\";"
    )
}

impl Marker {
    /// `first` is the number of its first script; the next ones follow.
    #[must_use]
    pub fn begins(first: u64, now: Millis) -> (Self, Vec<Wants>) {
        let mut new = Self {
            next: first,
            asked: Vec::new(),
            moved: None,
            wheeled: None,
            submit: None,
            is_over: false,
        };
        let wants = vec![new.runs(Asked::Start, start(), now)];
        (new, wants)
    }

    /// Nothing of the page is marked but its picture, which goes with the message of this try.
    #[must_use]
    pub fn of_picture(of: &Value, now: Millis) -> (Self, Vec<Wants>) {
        let all = json!({"type": "picked", "elements": [], "try": of});
        let new = Self {
            next: 0,
            asked: Vec::new(),
            moved: None,
            wheeled: None,
            submit: Some((all, Then::Picture(now + ANSWERS))),
            is_over: false,
        };
        (new, vec![Wants::Picture])
    }

    /// Puts the page back. It waits for nothing.
    #[must_use]
    pub fn ends(&self) -> Script {
        apart(self.next, call("stop", &Value::Null))
    }

    /// The page went on or does not answer: it was said so, and there is nothing to end any more.
    #[must_use]
    pub fn is_over(&self) -> bool {
        self.is_over
    }

    fn number(&mut self) -> u64 {
        self.next += 1;
        self.next - 1
    }

    fn runs(&mut self, asked: Asked, body: String, now: Millis) -> Wants {
        let number = self.number();
        self.asked.push((number, asked, now + ANSWERS));
        Wants::Run(apart(number, body))
    }

    fn does(&mut self, asked: Asked, op: &str, with: &Value, now: Millis) -> Wants {
        self.runs(asked, call(op, with), now)
    }

    fn state(&mut self, now: Millis) -> Wants {
        self.does(Asked::State, "state", &Value::Null, now)
    }

    /// `{"type": "pick", "op": …}`.
    pub fn told(&mut self, message: &Value, now: Millis) -> Vec<Wants> {
        let number = |name: &str| message[name].as_f64().unwrap_or_default();
        let op = message["op"].as_str().unwrap_or_default();
        let first = match op {
            "submit" => {
                let asked = Asked::Submit(message["try"].clone());
                return vec![self.does(asked, op, &Value::Null, now)];
            }
            "erase" => {
                let at = json!({"x": number("x"), "y": number("y")});
                self.does(Asked::Erase(at.clone()), op, &at, now)
            }
            "rect" => {
                let rect = json!({"x": number("x"), "y": number("y"), "width": number("width"),
                    "height": number("height")});
                self.does(Asked::Rect(rect.clone()), op, &rect, now)
            }
            "style" => {
                let change = json!({"property": message["property"].as_str(),
                    "value": message["value"].as_str()});
                self.does(Asked::Is, op, &change, now)
            }
            "look" | "calm" => {
                self.moved = None;
                self.does(Asked::Is, op, &Value::Null, now)
            }
            _ => return Vec::new(),
        };
        vec![first, self.state(now)]
    }

    /// The person's pointer, of which the page gets nothing.
    pub fn mouse(&mut self, mouse: &Mouse, now: Millis) -> Vec<Wants> {
        // The bit of the shift key, as the socket has it.
        let at = json!({"x": mouse.at.0, "y": mouse.at.1, "shift": mouse.modifiers & 8 != 0});
        match mouse.act {
            Act::Up => vec![self.state(now)],
            Act::Down if mouse.button != Button::Left => Vec::new(),
            Act::Down => {
                self.moved = None;
                vec![self.does(Asked::Is, "press", &at, now)]
            }
            Act::Move if self.waits_for(|asked| matches!(asked, Asked::Move)) => {
                self.moved = Some(at);
                Vec::new()
            }
            Act::Move => vec![self.does(Asked::Move, "move", &at, now)],
        }
    }

    fn waits_for(&self, is: impl Fn(&Asked) -> bool) -> bool {
        self.asked.iter().any(|(_, asked, _)| is(asked))
    }

    /// Down and right for positive numbers, in pixels of the page.
    pub fn wheel(&mut self, (x, y): (f64, f64), (dx, dy): (f64, f64), now: Millis) -> Vec<Wants> {
        // Each turn is a script, which a slow page would have to get through one by one.
        if self.waits_for(|asked| matches!(asked, Asked::Wheel)) {
            let (_, (left, down)) = self.wheeled.unwrap_or_default();
            self.wheeled = Some(((x, y), (left + dx, down + dy)));
            return Vec::new();
        }
        let body = format!("const x = {x}, y = {y}, dx = {dx}, dy = {dy};{SCROLL}");
        vec![self.runs(Asked::Wheel, body, now)]
    }

    /// What came of a script of this number.
    pub fn answered(
        &mut self,
        number: u64,
        came: Result<String, String>,
        now: Millis,
    ) -> Vec<Wants> {
        let Some(at) = self.asked.iter().position(|(one, ..)| *one == number) else {
            return Vec::new();
        };
        let (_, asked, _) = self.asked.remove(at);
        let came = came.ok().and_then(|text| serde_json::from_str(&text).ok());
        if matches!(asked, Asked::React) {
            self.reacted(came.as_ref(), now);
            return Vec::new();
        }
        let came: Value = match came {
            Some(came) if came["gone"] != true => came,
            _ => return self.lost(),
        };
        match asked {
            Asked::Start if came == true => {
                vec![Wants::Says(json!({"type": "picking", "many": true}))]
            }
            Asked::Start => self.lost(),
            Asked::Is | Asked::React => Vec::new(),
            Asked::Move => match self.moved.take() {
                Some(at) => vec![self.does(Asked::Move, "move", &at, now)],
                None => Vec::new(),
            },
            Asked::Wheel => match self.wheeled.take() {
                Some((at, by)) => self.wheel(at, by, now),
                None => Vec::new(),
            },
            Asked::Erase(at) => vec![Wants::Says(
                json!({"type": "erased", "element": came == true,
                "x": at["x"], "y": at["y"]}),
            )],
            Asked::Rect(rect) => vec![Wants::Says(json!({"type": "boxed",
                "found": came.as_u64().unwrap_or(0), "rect": rect}))],
            Asked::State if came.is_object() => {
                let mut came = came;
                came["type"] = "selection".into();
                vec![Wants::Says(came)]
            }
            Asked::State => Vec::new(),
            Asked::Submit(of) if came.is_object() => self.submits(came, &of, now),
            Asked::Submit(_) => self.lost(),
        }
    }

    fn submits(&mut self, mut all: Value, of: &Value, now: Millis) -> Vec<Wants> {
        all["type"] = "picked".into();
        all["try"] = of.clone();
        let count = all["elements"].as_array().map_or(0, Vec::len);
        if count == 0 {
            self.submit = Some((all, Then::Calm(now + CALM)));
            return Vec::new();
        }
        self.submit = Some((all, Then::React));
        let number = self.number();
        self.asked.push((number, Asked::React, now + REACT));
        let name = format!("talia-marks-{number}-");
        let hears = Script {
            number,
            is_apart: false,
            body: reacts(&name, count),
        };
        // It hears the second, since it is there first.
        vec![
            Wants::Run(hears),
            self.runs(Asked::Is, names(&name, count), now),
        ]
    }

    /// Where the page has no React or does not answer, the elements stay as they are.
    fn reacted(&mut self, came: Option<&Value>, now: Millis) {
        let Some((all, then)) = &mut self.submit else {
            return;
        };
        let elements = all["elements"].as_array_mut().into_iter().flatten();
        let came = came.and_then(Value::as_array).into_iter().flatten();
        for (one, react) in elements.zip(came) {
            if let Some(record) = one["element"].as_object_mut().filter(|_| react.is_object()) {
                // Nothing else that the page put there. All of it is cut where it goes into a message.
                for name in ["componentName", "source"] {
                    record.insert(name.to_owned(), react[name].clone());
                }
            }
        }
        *then = Then::Calm(now + CALM);
    }

    /// The picture is there, or cannot be had.
    pub fn pictured(&mut self, is_there: bool) -> Vec<Wants> {
        let waits = |(_, then): &mut (Value, Then)| matches!(then, Then::Picture(_));
        match self.submit.take_if(waits) {
            Some((all, _)) if is_there => vec![Wants::Says(all)],
            _ => Vec::new(),
        }
    }

    /// The page is no more, or another one.
    pub fn lost(&mut self) -> Vec<Wants> {
        if std::mem::replace(&mut self.is_over, true) {
            return Vec::new();
        }
        let gone = json!({"type": "picked", "element": null});
        vec![Wants::Run(self.ends()), Wants::Says(gone)]
    }

    pub fn tend(&mut self, now: Millis) -> Vec<Wants> {
        let is_late = |(_, _, until): &mut (u64, Asked, Millis)| *until <= now;
        for (_, asked, _) in self.asked.extract_if(.., is_late).collect::<Vec<_>>() {
            match asked {
                Asked::React => self.reacted(None, now),
                _ => return self.lost(),
            }
        }
        match &mut self.submit {
            Some((_, then)) if matches!(&*then, Then::Calm(at) if *at <= now) => {
                *then = Then::Picture(now + ANSWERS);
                vec![Wants::Picture]
            }
            Some((_, Then::Picture(until))) if *until <= now => {
                self.submit = None;
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    /// When to come again.
    #[must_use]
    pub fn due(&self) -> Option<Millis> {
        let submit = self.submit.as_ref().and_then(|(_, then)| match then {
            Then::React => None,
            Then::Calm(at) | Then::Picture(at) => Some(*at),
        });
        let asked = self.asked.iter().map(|(_, _, until)| *until);
        asked.chain(submit).min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(wants: &[Wants]) -> Vec<&Script> {
        let scripts = wants.iter().filter_map(|one| match one {
            Wants::Run(script) => Some(script),
            _ => None,
        });
        scripts.collect()
    }

    fn begun() -> Marker {
        let (mut marker, wants) = Marker::begins(7, 0);
        assert!(matches!(&wants[..], [Wants::Run(start)] if start.number == 7 && start.is_apart));
        let said = marker.answered(7, Ok("true".into()), 10);
        assert_eq!(
            said,
            [Wants::Says(json!({"type": "picking", "many": true}))]
        );
        marker
    }

    fn mouse(act: Act, x: f64) -> Mouse {
        Mouse {
            act,
            at: (x, 0.0),
            button: Button::Left,
            held: 0,
            clicks: 1,
            modifiers: 0,
            picking: true,
        }
    }

    #[test]
    fn a_fast_pointer_asks_the_page_once_at_a_time() {
        let mut marker = begun();
        let first = marker.mouse(&mouse(Act::Move, 1.0), 20);
        assert_eq!(run(&first).len(), 1);
        for x in 2..100 {
            assert!(marker.mouse(&mouse(Act::Move, x.into()), 20).is_empty());
        }
        let next = marker.answered(run(&first)[0].number, Ok("true".into()), 30);
        assert!(run(&next)[0].body.contains("\"x\":99.0"));
        // A press is where it is itself.
        marker.mouse(&mouse(Act::Move, 3.0), 30);
        assert_eq!(marker.mouse(&mouse(Act::Down, 4.0), 30).len(), 1);
        assert!(
            marker
                .answered(run(&next)[0].number, Ok("true".into()), 40)
                .is_empty()
        );
    }

    #[test]
    fn a_fast_wheel_asks_the_page_once_at_a_time_and_goes_as_far() {
        let mut marker = begun();
        let first = marker.wheel((5.0, 5.0), (0.0, 10.0), 20);
        assert_eq!(run(&first).len(), 1);
        for x in 1..=100 {
            assert!(marker.wheel((x.into(), 5.0), (1.0, 10.0), 20).is_empty());
        }
        let next = marker.answered(run(&first)[0].number, Ok("true".into()), 30);
        assert!({ &run(&next)[0].body }.starts_with("const x = 100, y = 5, dx = 100, dy = 1000;"));
        let last = marker.answered(run(&next)[0].number, Ok("true".into()), 40);
        assert!(last.is_empty() && marker.due().is_none());
    }

    #[test]
    fn a_page_that_went_on_or_does_not_answer_ends_it_once() {
        for came in [Ok("{\"gone\":true}".to_owned()), Err("no".to_owned())] {
            let mut marker = begun();
            let looks = marker.told(&json!({"type": "pick", "op": "look"}), 20);
            let ended = marker.answered(run(&looks)[0].number, came, 30);
            let gone = json!({"type": "picked", "element": null});
            assert!(matches!(&ended[..], [Wants::Run(_), Wants::Says(said)] if *said == gone));
            assert!(marker.is_over() && marker.lost().is_empty());
        }
        let mut marker = begun();
        marker.mouse(&mouse(Act::Down, 1.0), 20);
        assert!(marker.tend(20 + ANSWERS - 1).is_empty());
        assert_eq!(marker.tend(20 + ANSWERS).len(), 2);
    }

    #[test]
    fn what_goes_with_the_message_waits_for_the_components_and_the_picture() {
        let mut marker = begun();
        let submit = marker.told(&json!({"type": "pick", "op": "submit", "try": 3}), 20);
        let all = json!({"view": [10, 10], "elements": [{"id": "a", "element": {"tagName": "p"}},
            {"id": "b", "element": {"tagName": "b"}}], "styleChanges": []});
        let asks = marker.answered(run(&submit)[0].number, Ok(all.to_string()), 30);
        let [hears, names] = run(&asks)[..] else {
            panic!("two scripts")
        };
        assert!(!hears.is_apart && names.is_apart);
        marker.answered(names.number, Ok("true".into()), 40);
        let react = json!([null, {"componentName": "Buoy", "source": null, "more": "x"}]);
        assert!(
            marker
                .answered(hears.number, Ok(react.to_string()), 40)
                .is_empty()
        );
        assert_eq!(marker.due(), Some(40 + CALM));
        assert_eq!(marker.tend(40 + CALM), [Wants::Picture]);
        let said = marker.pictured(true);
        let [Wants::Says(said)] = &said[..] else {
            panic!("it is said")
        };
        assert_eq!((&said["type"], &said["try"]), (&json!("picked"), &json!(3)));
        assert_eq!(said["elements"][0]["element"], json!({"tagName": "p"}));
        assert_eq!(
            said["elements"][1]["element"],
            json!({"tagName": "b", "componentName": "Buoy", "source": null})
        );
        assert!(marker.pictured(true).is_empty());
    }

    #[test]
    fn a_page_that_says_nothing_of_its_components_holds_nothing_up() {
        let mut marker = begun();
        let submit = marker.told(&json!({"type": "pick", "op": "submit", "try": 1}), 0);
        let all = json!({"elements": [{"id": "a", "element": {}}]});
        let asks = marker.answered(run(&submit)[0].number, Ok(all.to_string()), 0);
        marker.answered(run(&asks)[1].number, Ok("true".into()), 0);
        assert!(marker.tend(REACT).is_empty() && !marker.is_over());
        assert_eq!(marker.tend(REACT + CALM), [Wants::Picture]);
        // Without a picture nothing is said, and the marking goes on.
        assert!(marker.tend(REACT + CALM + ANSWERS).is_empty() && !marker.is_over());
        assert!(marker.pictured(true).is_empty() && marker.due().is_none());
    }
}
