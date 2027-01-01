use serde_json::Value;

use super::super::label_as;
use super::*;

const CONNECT: &str =
    "https://0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef.connect.invalid";

/// The address talia saves for one of the script's.
fn saved(address: &str) -> String {
    match address {
        "connect" => CONNECT.to_owned(),
        "ssh" => "http://0123456789abcdef.ssh.invalid".to_owned(),
        _ => address.to_owned(),
    }
}

/// Address, whether it was found, and what it is called, of the whole list.
fn listed(own: &[String], told: &FoundWays) -> Vec<(String, bool, String)> {
    let mut all: Vec<_> = { own.iter() }
        .map(|way| (way.clone(), false, super::super::label(way)))
        .collect();
    for (at, one) in told.among(own) {
        let label = label_as(&one.origin, one.kind());
        all.insert(at, (one.origin.clone(), true, label));
    }
    all
}

#[test]
fn what_a_machine_tells_goes_among_the_ways_as_upstreams() {
    let said = include_str!("../../../tests/upstream/expected/routes_found.json");
    let said: Value = serde_json::from_str(said).unwrap();
    let cases = said["cases"].as_array().unwrap();
    assert!(!cases.is_empty());
    for case in cases {
        let own: Vec<String> = { case["saved"].as_array().unwrap().iter() }
            .map(|one| saved(one.as_str().unwrap()))
            .collect();
        // Nothing is taken over SSH, which the worker sees to.
        let opens = case["over"] == "connect";
        let mut told = FoundWays::default();
        for step in case["steps"].as_array().unwrap() {
            let before = listed(&own, &told);
            if opens {
                told.hear(&step["told"], CONNECT, true, true);
            }
            let mut now = listed(&own, &told);
            let routes = step["routes"].as_array().unwrap();
            // Upstream uses the number of a network that may be any, over plain HTTP. Here it is not
            // taken unless it is Tailscale's.
            let taken = |one: &&Value| one["kind"] != "vpn";
            let differs = !routes.iter().all(|one| taken(&one));
            assert!(differs || step["news"] == (before != now), "{step}");
            let mut expected: Vec<_> = { routes.iter().filter(taken) }
                .map(|one| {
                    let label = one["label"].as_str().unwrap().replace("T3", "Talia");
                    let found = one["found"].as_bool().unwrap();
                    (saved(one["address"].as_str().unwrap()), found, label)
                })
                .collect();
            // The place is another one there: `behind_talia_connect_where_it_was_put_first`.
            if own.len() > 1 && own[0] == CONNECT {
                now.sort();
                expected.sort();
            }
            assert_eq!(now, expected, "{step}");
        }
        let left: Vec<String> = own.iter().filter(|way| *way != CONNECT).cloned().collect();
        let expected: Vec<_> = { case["left"].as_array().unwrap().iter() }
            .map(|one| saved(one["address"].as_str().unwrap()))
            .collect();
        assert_eq!(left, expected);
        assert!(told.among(&left).is_empty());
    }
}

/// Different from upstream, which puts them before it.
#[test]
fn behind_talia_connect_where_it_was_put_first() {
    const LAN: &str = "http://192.168.1.10:3773";
    const PUBLIC: &str = "https://desk.example.com";
    const FOUND: [&str; 2] = ["http://10.0.0.7:3773", "https://desk.tail1234.ts.net"];
    let told = serde_json::json!([
        {"httpBaseUrl": FOUND[0], "kind": "lan"},
        {"httpBaseUrl": FOUND[1], "kind": "tailnet"},
    ]);
    let mut ways = FoundWays::default();
    assert!(ways.hear(&told, CONNECT, true, true));
    let [near, tailscale] = FOUND;
    for (own, all) in [
        (&[CONNECT][..], &[near, tailscale, CONNECT][..]),
        (&[LAN, CONNECT], &[LAN, near, tailscale, CONNECT]),
        (&[CONNECT, LAN], &[CONNECT, LAN, near, tailscale]),
        (&[CONNECT, PUBLIC], &[CONNECT, near, tailscale, PUBLIC]),
        (
            &[PUBLIC, CONNECT, LAN],
            &[PUBLIC, CONNECT, LAN, near, tailscale],
        ),
    ] {
        let own: Vec<String> = own.iter().map(|one| (*one).to_owned()).collect();
        let now: Vec<String> = { listed(&own, &ways).into_iter() }
            .map(|(address, ..)| address)
            .collect();
        assert_eq!(now, all);
    }
}

/// Upstream has them all in one list, which a person puts in order (`reorderRoutes`).
#[test]
fn where_a_person_put_them_they_stay() {
    const LAN: &str = "http://192.168.1.10:3773";
    const PUBLIC: &str = "https://desk.example.com";
    const NEAR: &str = "http://10.0.0.7:3773";
    const OTHER: &str = "http://10.0.0.8:3773";
    const TAILSCALE: &str = "https://desk.tail1234.ts.net";
    let one = |origin: &str| Found {
        origin: origin.to_owned(),
        tailscale: origin == TAILSCALE,
        held: false,
        sure: false,
        account_only: false,
    };
    let names = |all: &[&str]| -> Vec<String> { all.iter().map(|&one| one.to_owned()).collect() };
    let now = |found: &[&str], order: &[&str], own: &[&str]| -> Vec<String> {
        let ways = FoundWays {
            account: CONNECT.to_owned(),
            found: found.iter().map(|&origin| one(origin)).collect(),
            order: names(order),
            ..FoundWays::default()
        };
        { listed(&names(own), &ways).into_iter() }
            .map(|(address, ..)| address)
            .collect()
    };
    let order = [NEAR, CONNECT, TAILSCALE, LAN];
    for (found, order, own, all) in [
        (
            &[TAILSCALE, NEAR][..],
            &order[..],
            &[CONNECT, LAN][..],
            &order[..],
        ),
        // The account alone, on either side of it.
        (
            &[NEAR, TAILSCALE],
            &[TAILSCALE, CONNECT, NEAR],
            &[CONNECT],
            &[TAILSCALE, CONNECT, NEAR],
        ),
        // Another copy of the app put the saved ones in order: each stays by the one before it.
        (
            &[NEAR, TAILSCALE],
            &order,
            &[LAN, CONNECT],
            &[LAN, NEAR, CONNECT, TAILSCALE],
        ),
        // One is not told now, one is new, and one of the saved is not known yet.
        (
            &[TAILSCALE],
            &order,
            &[CONNECT, LAN],
            &[CONNECT, TAILSCALE, LAN],
        ),
        (
            &[OTHER, TAILSCALE],
            &[LAN, CONNECT, TAILSCALE],
            &[LAN, CONNECT],
            &[LAN, OTHER, CONNECT, TAILSCALE],
        ),
        (
            &[NEAR],
            &[LAN, CONNECT, PUBLIC, NEAR],
            &[LAN, CONNECT],
            &[LAN, CONNECT, NEAR],
        ),
        // Nothing of the order is there any more.
        (
            &[NEAR],
            &[NEAR, PUBLIC],
            &[LAN, CONNECT],
            &[LAN, NEAR, CONNECT],
        ),
    ] {
        assert_eq!(now(found, order, own), all, "{order:?} {own:?}");
    }
}

#[test]
fn over_another_way_one_goes_and_none_comes() {
    let (one, two) = ("http://192.168.1.10:3773", "http://10.0.0.7:3773");
    let tells = |origins: &[&str]| -> Value {
        let one = |origin: &&str| serde_json::json!({"httpBaseUrl": origin, "kind": "lan"});
        origins.iter().map(one).collect()
    };
    let mut told = FoundWays::default();
    assert!(told.hear(&tells(&[one]), CONNECT, true, true));
    assert!(!told.hear(&tells(&[one, two]), CONNECT, false, true));
    let origins: Vec<_> = told.found.iter().map(|one| &*one.origin).collect();
    assert_eq!(origins, [one]);
    assert!(told.hear(&tells(&[two]), CONNECT, false, true));
    assert!(told.found.is_empty());

    // Another way over the account begins with none.
    assert!(told.hear(&tells(&[one]), CONNECT, true, true));
    let other = CONNECT.replace("012345", "543210");
    assert!(told.among(std::slice::from_ref(&other)).is_empty());
    assert!(told.hear(&tells(&[one, two]), &other, false, true));
    assert!(told.found.is_empty());
}

#[test]
fn a_machine_that_tells_of_very_many_is_heard_of_some() {
    let tells = |count: usize| -> Value {
        // Each twice, which counts once.
        let one = |at: usize| format!("http://10.0.{}.{}:3773", at / 2 / 256, at / 2 % 256);
        (0..count * 2)
            .map(|at| serde_json::json!({"httpBaseUrl": one(at), "kind": "lan"}))
            .collect()
    };
    let mut told = FoundWays::default();
    assert!(told.hear(&tells(MOST), CONNECT, true, true));
    assert_eq!(told.found.len(), MOST);
    assert!(!told.hear(&tells(5_000), CONNECT, true, true));
    assert_eq!(told.found.len(), MOST);
}

#[test]
fn it_is_asked_before_an_address_that_nothing_encrypts() {
    let one = |origin: &str, tailscale| Found {
        origin: origin.to_owned(),
        tailscale,
        held: false,
        sure: false,
        account_only: false,
    };
    for asks in [
        one("http://192.168.1.10:3773", false),
        // What the machine says of it does not make it one of Tailscale's.
        one("http://192.168.1.10:3773", true),
        one("http://desk.local:3773", true),
        one("http://desk:3773", true),
        one("http://desk.example.com", true),
        one("http://10.0.0.7", false),
        one("http://172.16.0.1:3773", false),
        one("http://172.31.255.254:3773", false),
        one("http://169.254.1.2:3773", false),
        one("http://ts.net.example.com", true),
        one("http://[fd00::1]:3773", true),
        one("http://[fe80::1]:3773", false),
        // Behind a subnet router of Tailscale's.
        one("http://[fd7a:115c:a1e0:b1a:0:7:a01:101]:3773", true),
    ] {
        assert!(asks.asks() && asks.is_used(), "{asks:?}");
        assert_eq!(asks.over(), Some(Over::Home), "{asks:?}");
    }
    for never in [
        one("http://172.15.255.254:3773", false),
        one("http://172.32.0.1:3773", false),
        one("http://203.0.113.7:3773", true),
        // Other networks give out these numbers too.
        one("http://100.80.1.2:3773", false),
        one("http://[::ffff:100.80.1.2]:3773", false),
        one("http://100.128.1.2:3773", true),
        one("http://[2001:db8::1]:3773", true),
        one("no address", true),
    ] {
        assert!(!never.asks() && !never.is_used(), "{never:?}");
        assert_eq!(never.over(), Some(Over::Home), "{never:?}");
        let told = serde_json::json!([{
            "httpBaseUrl": never.origin,
            "kind": if never.tailscale { "tailnet" } else { "lan" },
        }]);
        assert!(
            !FoundWays::default().hear(&told, "", true, true),
            "{never:?}"
        );
    }
    for encrypted in [
        one("https://192.168.1.10:3773", false),
        one("https://desk.local", false),
        one("https://desk.tail1234.ts.net", true),
        one("https://203.0.113.7", false),
    ] {
        assert!(!encrypted.asks() && encrypted.is_used());
        assert_eq!(encrypted.over(), None);
    }
    for by_tailscale in [
        one("http://100.80.1.2:3773", true),
        one("http://[fd7a:115c:a1e0::1]:3773", false),
        one("http://desk.tail1234.ts.net:3773", false),
    ] {
        assert!(!by_tailscale.asks() && by_tailscale.is_used());
        assert_eq!(by_tailscale.over(), Some(Over::Tailscale));
    }
}

#[test]
fn of_what_somebody_in_between_can_change_no_name_is_taken_that_may_be_anybodys() {
    let told: Vec<_> = [
        ("http://192.168.1.10:3773", "lan"),
        ("http://100.80.1.2:3773", "tailnet"),
        ("https://100.80.1.2:3773", "tailnet"),
        ("https://desk.tail1234.ts.net", "tailnet"),
        ("https://desk.example.com", "tailnet"),
        ("https://192.168.1.10:3773", "lan"),
        ("https://203.0.113.7", "lan"),
        ("https://ts.net.example.com", "lan"),
    ]
    .iter()
    .map(|(origin, kind)| serde_json::json!({"httpBaseUrl": origin, "kind": kind}))
    .collect();
    let told = serde_json::Value::Array(told);
    let taken: Vec<_> = { read_in_doubt(&told).into_iter() }
        .map(|one| (one.over(), one.origin))
        .collect();
    let of = |over, origin: &str| (Some(over), origin.to_owned());
    assert_eq!(
        taken,
        [
            of(Over::Home, "http://192.168.1.10:3773"),
            of(Over::Tailscale, "http://100.80.1.2:3773"),
            of(Over::Tailscale, "https://100.80.1.2:3773"),
            of(Over::Tailscale, "https://desk.tail1234.ts.net"),
        ]
    );
    let sure = read(&told);
    assert_eq!(sure.len(), 8);
    assert!(sure.iter().all(|one| !one.held));
}

/// Those that need no account go with the way that they came over, and with that alone.
#[test]
fn without_an_account_they_go_with_the_pairing_that_they_came_over() {
    let (own, home) = ("https://studio.example", "http://192.168.7.2:3773");
    let one = |origin: &str, own: &str| Beside {
        found: Found {
            origin: origin.to_owned(),
            tailscale: true,
            held: false,
            sure: false,
            account_only: false,
        },
        own: own.to_owned(),
    };
    let told = FoundWays {
        account: CONNECT.to_owned(),
        found: vec![one("http://192.168.7.3:3773", own).found],
        beside: vec![one("http://100.80.1.2:3773", own), one(home, own)],
        ..FoundWays::default()
    };
    let among = |saved: &[&str]| -> Vec<(usize, String)> {
        let saved: Vec<String> = saved.iter().map(|way| (*way).to_owned()).collect();
        { told.among(&saved).into_iter() }
            .map(|(at, found)| (at, found.origin.clone()))
            .collect()
    };
    let ways = |all: &[(usize, String)]| all.iter().map(|(_, way)| way.clone()).collect::<Vec<_>>();
    let mut alone = ways(&among(&[own]));
    alone.sort();
    assert_eq!(alone, ["http://100.80.1.2:3773", home]);
    // The person paired one of them as well.
    assert_eq!(ways(&among(&[home, own])), ["http://100.80.1.2:3773"]);
    assert_eq!(among(&["https://another.example"]), []);
    assert_eq!(ways(&among(&[own, CONNECT])).len(), 3);
    assert!(told.is_beside(home) && !told.is_beside("http://192.168.7.3:3773"));
}

#[test]
fn an_address_for_the_account_alone_is_known_as_one() {
    let (home, both) = ("http://192.168.7.2:3773", "http://192.168.7.3:3773");
    let told = serde_json::json!([
        {"httpBaseUrl": home, "kind": "lan", "accountOnly": true},
        {"httpBaseUrl": both, "kind": "lan", "accountOnly": true},
        {"httpBaseUrl": both, "kind": "lan"},
    ]);
    let mut ways = FoundWays::default();
    assert!(ways.hear(&told, CONNECT, true, true));
    // Also after it was kept, which an app from before does without.
    let kept = serde_json::to_string(&ways).unwrap();
    assert_eq!(kept.matches("accountOnly").count(), 1, "{kept}");
    let mut ways: FoundWays = serde_json::from_str(&kept).unwrap();
    assert!(ways.is_account_only(home) && !ways.is_account_only(both));
    assert_eq!(ways.among(&[CONNECT.to_owned()]).len(), 2);
    let told = serde_json::json!([{"httpBaseUrl": home, "kind": "lan"}]);
    assert!(ways.hear(&told, CONNECT, true, true) && !ways.is_account_only(home));
}

/// The server tells them to the devices of the account alone, so silence over another session says
/// nothing of them.
#[test]
fn an_address_for_the_account_alone_stays_where_it_is_not_told() {
    let (home, other) = ("http://192.168.7.2:3773", "http://192.168.7.3:3773");
    let told = serde_json::json!([
        {"httpBaseUrl": home, "kind": "lan", "accountOnly": true},
        {"httpBaseUrl": other, "kind": "lan"},
    ]);
    let mut ways = FoundWays::default();
    assert!(ways.hear(&told, CONNECT, true, true));
    let none = serde_json::json!([]);
    for opens in [true, false] {
        let mut ways = ways.clone();
        assert!(ways.hear(&none, CONNECT, opens, false));
        let origins: Vec<_> = ways.found.iter().map(|one| &*one.origin).collect();
        assert_eq!(origins, [home]);
        // What it is told of itself counts, and over the account silence does too.
        let now = serde_json::json!([{"httpBaseUrl": home, "kind": "lan"}]);
        assert!(ways.hear(&now, CONNECT, opens, false) && !ways.is_account_only(home));
        assert!(ways.hear(&none, CONNECT, opens, false) && ways.found.is_empty());
    }
    assert!(ways.hear(&none, CONNECT, true, true) && ways.found.is_empty());
}
