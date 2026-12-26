use std::cell::RefCell;

use serde_json::Value;
use tokio::time::Instant;

use super::*;

const CONNECT: &str =
    "https://0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef.connect.invalid";

fn said() -> Value {
    serde_json::from_str(include_str!("../../tests/upstream/expected/routes.json")).unwrap()
}

fn list(value: &Value) -> Vec<String> {
    let text = |one: &Value| saved(one.as_str().unwrap());
    value.as_array().unwrap().iter().map(text).collect()
}

/// The address talia saves for one of the script's.
fn saved(address: &str) -> String {
    match address {
        "connect" => CONNECT.to_owned(),
        "ssh" => "http://0123456789abcdef.ssh.invalid".to_owned(),
        _ => address.to_owned(),
    }
}

#[test]
fn names_kinds_and_order_are_upstreams() {
    let said = said();
    assert!(over_connect(CONNECT));
    for one in said["names"].as_array().unwrap() {
        let address = saved(one["address"].as_str().unwrap());
        let kind = match Kind::of(&address) {
            Kind::Loopback => "loopback",
            Kind::Lan => "lan",
            Kind::Tailnet => "tailnet",
            Kind::Vpn => "vpn",
            Kind::Public => "public",
            Kind::Ssh => "ssh",
            Kind::Connect => "relay",
        };
        assert_eq!(one["kind"], kind, "{address}");
        let label = label(&address).replace("Talia", "T3");
        assert_eq!(one["label"], label.as_str(), "{address}");
    }
    for one in said["added"].as_array().unwrap() {
        let mut routes = list(&one["saved"]);
        let add = saved(one["add"].as_str().unwrap());
        if !routes.contains(&add) {
            let at = place(routes.iter().map(String::as_str), &add);
            routes.insert(at, add);
        }
        assert_eq!(routes, list(&one["routes"]), "{one}");
    }
}

/// The ways of one of the script's attempts.
struct Played {
    ways: Vec<Value>,
    since: Instant,
    tried: RefCell<Vec<(String, u64)>>,
}

impl Dial for Played {
    type Up = ();
    type Error = &'static str;

    fn check(&self, at: usize) -> impl Future<Output = Check> + Send + 'static {
        let way = self.ways[at].clone();
        async move {
            let answer = way["check"].as_u64().map(Duration::from_millis);
            match answer {
                _ if way["way"] == "connect" || way["way"] == "ssh" => Check::Unchecked,
                Some(answer) => {
                    tokio::time::sleep(answer).await;
                    match way["other"] == true {
                        true => Check::Silent,
                        false => Check::Answered,
                    }
                }
                None => {
                    tokio::time::sleep(CHECK).await;
                    Check::Silent
                }
            }
        }
    }

    async fn connect(&self, at: usize) -> Result<(), &'static str> {
        let after = u64::try_from(self.since.elapsed().as_millis()).unwrap();
        let way = self.ways[at]["way"].as_str().unwrap().to_owned();
        self.tried.borrow_mut().push((way, after / 100 * 100));
        match self.ways[at]["connect"].as_str().unwrap() {
            "up" => Ok(()),
            "later" => Err("later"),
            "refused" => Err("refused"),
            "not-taken" => Err("not-taken"),
            "by-account" => Err("by-account"),
            "unsupported" => Err("unsupported"),
            other => panic!("{other}"),
        }
    }

    fn class(&self, _at: usize, error: &&'static str) -> Class {
        match *error {
            "later" => Class::Later,
            "refused" => Class::Refused,
            "not-taken" => Class::NotTaken,
            "by-account" => Class::ByAccount,
            _ => Class::Unsupported,
        }
    }
}

#[tokio::test(start_paused = true)]
async fn the_ways_are_tried_as_upstream_tries_them() {
    let said = said();
    let attempts = said["attempts"].as_array().unwrap();
    assert!(attempts.len() > 30);
    for one in attempts {
        let name = one["name"].as_str().unwrap();
        let ways = one["ways"].as_array().unwrap().clone();
        let at = |way: &str| ways.iter().position(|one| one["way"] == way).unwrap();
        let kinds: Vec<Kind> = { ways.iter() }
            .map(|one| Kind::of(&saved(one["way"].as_str().unwrap())))
            .collect();
        let cooled = one["plan"]["cooled"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let plan = Plan {
            cooled: cooled.iter().map(|way| at(way.as_str().unwrap())).collect(),
            prior: one["plan"]["prior"].as_str().map(at),
            offset: usize::try_from(one["plan"]["offset"].as_u64().unwrap_or(0)).unwrap(),
        };
        let played = Played {
            ways: ways.clone(),
            since: Instant::now(),
            tried: RefCell::default(),
        };
        let order: Vec<usize> = (0..ways.len()).collect();
        let (over, tried) = connect(&played, &kinds, &order, &plan).await;
        let after = u64::try_from(played.since.elapsed().as_millis()).unwrap() / 100 * 100;
        assert_eq!(one["after"], after, "{name}");
        let expected: Vec<(String, u64)> = { one["tried"].as_array().unwrap().iter() }
            .map(|one| {
                let way = one["way"].as_str().unwrap().to_owned();
                (way, one["after"].as_u64().unwrap())
            })
            .collect();
        assert_eq!(*played.tried.borrow(), expected, "{name}");
        let named: Vec<&Value> = tried.ways.iter().map(|at| &ways[*at]["way"]).collect();
        assert_eq!(
            named,
            expected.iter().map(|one| &one.0).collect::<Vec<_>>(),
            "{name}"
        );
        match over {
            Ok((at, ())) => {
                assert_eq!(one["up"], ways[at]["way"], "{name}");
                let not_taken: Vec<&Value> =
                    tried.not_taken.iter().map(|at| &ways[*at]["way"]).collect();
                assert_eq!(one["notTaken"], serde_json::json!(not_taken), "{name}");
            }
            Err(error) => assert_eq!(one["failed"], error.unwrap(), "{name}"),
        }
    }
}
