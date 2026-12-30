//! That a server was frozen for a while, which it tells whoever connects within five minutes
//! (`connection/hostFreeze.ts`). It leaves out what was shorter than five seconds.

use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Freeze {
    /// When the server saw it: two with the same are one.
    pub at: String,
    pub title: String,
    pub words: String,
}

/// What the configuration of the server on `host` tells of one.
#[must_use]
pub fn told(config: &Value, host: &str) -> Option<Freeze> {
    let stall = &config["lastEventLoopStall"];
    let at = stall["detectedAt"].as_str()?.to_owned();
    let seconds = (stall["durationMs"].as_f64()? / 1000.0).round();
    let cores = stall["cpuCount"].as_f64()?;
    let load = stall["loadAverage"].as_f64();
    let words = match load.filter(|load| *load > cores) {
        Some(load) => {
            let load = load.round();
            let s = if stall["cpuCount"] == 1 { "" } else { "s" };
            format!("Its CPU is overloaded (load {load} on {cores} core{s}).")
        }
        // It may be a T3 Code server as well as one of talia's.
        None => format!("The server on {host} was too busy to answer."),
    };
    Some(Freeze {
        at,
        title: format!("{host} froze for {seconds}s"),
        words,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_freeze_is_told_in_the_web_apps_words() {
        let text = include_str!("../tests/upstream/expected/host_freeze.json");
        let recorded: Vec<Value> = serde_json::from_str(text).expect("the expectations are JSON");
        assert!(!recorded.is_empty());
        for case in recorded {
            let freeze = told(&json!({"lastEventLoopStall": case["stall"]}), "Workshop");
            let freeze = freeze.expect("a freeze");
            assert_eq!(freeze.title, case["title"], "{case}");
            let words = case["description"].as_str().expect("words");
            assert_eq!(freeze.words, words.replace("T3 Code on", "The server on"));
            assert_eq!(freeze.at, case["stall"]["detectedAt"]);
        }
        assert_eq!(told(&json!({"providers": []}), "Workshop"), None);
    }
}
