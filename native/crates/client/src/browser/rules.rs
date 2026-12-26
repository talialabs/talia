//! What a page may not ask for, as WebKit's "content rules": `localhost`, and the local network of the
//! computer that the tab is on. The app of upstream's has this from Chromium, which asks the person
//! before a public page reaches such an address, and there the answer is no.
//!
//! WebKit has only the address to go by. A name of a public site that is given out for an address of
//! the local network is not known for one.

use serde_json::{Value, json};

const START: &str = "^[a-z]+://([^/@]*@)?";
const END: &str = "(:[0-9]+)?/";

/// The addresses in one of the lists that `native/web-linux/tabs.c` takes too.
fn of(list: &str) -> Vec<String> {
    let hosts = { list.lines() }.filter_map(|line| {
        let host = line.strip_suffix(',')?;
        serde_json::from_str::<String>(host).ok()
    });
    hosts.map(|host| format!("{START}{host}{END}")).collect()
}

fn own() -> Vec<String> {
    of(include_str!("../../../../web-linux/own-hosts.h"))
}

fn local() -> Vec<String> {
    of(include_str!("../../../../web-linux/local-hosts.h"))
}

/// Nothing of the local network for the pages that `are` says. Going there is no matter of this: the
/// page is from there then.
fn no_local(are: &str, tops: &[String]) -> Vec<Value> {
    let blocks = local().into_iter().map(|address| {
        json!({"trigger": {"url-filter": address, are: tops}, "action": {"type": "block"}})
    });
    blocks.collect()
}

/// While the server is on this computer. `localhost` is as near as the local network, and open to
/// every page.
#[must_use]
pub fn server_here() -> String {
    let mut rules = no_local("unless-top-url", &[own(), local()].concat());
    rules.extend(own().into_iter().map(|address| {
        json!({"trigger": {"url-filter": address}, "action": {"type": "ignore-previous-rules"}})
    }));
    Value::from(rules).to_string()
}

/// While the server is on another computer: no page gets anything from `localhost` of this one, by
/// whatever name, nor from the server's except one that is from there. That one is far from the
/// local network of this computer too.
#[must_use]
pub fn server_elsewhere() -> String {
    let mut rules = no_local("unless-top-url", &local());
    // `localhost` is a word like the name of a router.
    rules.extend(no_local("if-top-url", &own()));
    rules.extend(
        own().into_iter().map(
            |address| json!({"trigger": {"url-filter": address}, "action": {"type": "block"}}),
        ),
    );
    let there = format!(r"{START}([^/:@]*\.)?talia-[a-z2-7]+\.localhost{END}");
    rules.push(json!({
        "trigger": {"url-filter": there, "if-top-url": [there]},
        "action": {"type": "ignore-previous-rules"},
    }));
    Value::from(rules).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As WebKit reads them: without regard to upper and lower case, the last that fits counts.
    fn is_let(rules: &str, url: &str, page: &str) -> bool {
        let rules: Value = serde_json::from_str(rules).expect("rules");
        let fits = |pattern: &Value, url: &str| {
            let pattern = format!("(?i){}", pattern.as_str().expect("a pattern"));
            regex::Regex::new(&pattern).expect(&pattern).is_match(url)
        };
        let mut is = true;
        for rule in rules.as_array().expect("a list") {
            let trigger = &rule["trigger"];
            let is_of = |tops: &Value| {
                let tops = tops.as_array();
                tops.map(|all| all.iter().any(|one| fits(one, page)))
            };
            if fits(&trigger["url-filter"], url)
                && is_of(&trigger["if-top-url"]).unwrap_or(true)
                && !is_of(&trigger["unless-top-url"]).unwrap_or(false)
            {
                is = rule["action"]["type"] == "ignore-previous-rules";
            }
        }
        is
    }

    fn long(words: &str) -> String {
        words.replace("LO", "talia-aaaaaaaa.localhost")
    }

    #[test]
    fn no_page_but_one_of_there_gets_anything_from_localhost() {
        let rules = server_elsewhere();
        let is_let = |url: &str, page: &str| is_let(&rules, url, page);
        let there = long("http://LO:3000/a");
        let site = "https://example.com/?http://talia-aaaaaaaa.localhost/";
        for own in [
            "http://localhost/",
            "http://LOCALHOST:3000/a",
            "https://localhost./",
            "http://me:word@localhost:1/",
            "ws://app.localhost:3000/",
            "http://app.localhost../",
            "http://localhost.localdomain/",
            "http://ip6-localhost/",
            "http://127.0.0.1:3000/",
            "http://127.1.2.3/",
            "http://0.0.0.0:3000/",
            "http://[::1]:3000/",
            "http://[::]/",
            "http://[::ffff:7f00:1]/",
            "http://[::ffff:0:0]/",
        ] {
            assert!(!is_let(own, &there), "{own}");
            assert!(!is_let(own, site), "{own}");
        }
        for other in [
            "http://LO:3000/",
            "ws://app.LO:1/",
            "http://ip-127-0-0-1.LO/",
        ] {
            let other = long(other);
            assert!(is_let(&other, &there), "{other}");
            assert!(is_let(&other, &other), "{other}");
            assert!(!is_let(&other, site), "{other}");
            assert!(!is_let(&other, "http://localhost/"), "{other}");
        }
        for foreign in [
            "https://example.com/",
            "https://localhost.example.com/",
            "https://mylocalhost.example/",
            "https://example.com/?to=http://localhost/",
            "https://example.com/@localhost/",
            "http://128.0.0.1/",
        ] {
            assert!(is_let(foreign, site), "{foreign}");
            assert!(is_let(foreign, &there), "{foreign}");
        }
    }

    #[test]
    fn no_public_page_gets_anything_from_the_local_network() {
        let (here, elsewhere) = (server_here(), server_elsewhere());
        let is_let_here = |url: &str, page: &str| is_let(&here, url, page);
        let is_let_far = |url: &str, page: &str| is_let(&elsewhere, url, page);
        let is_let = |url: &str, page: &str| {
            let is = is_let_here(url, page);
            assert_eq!(is, is_let_far(url, page), "{url} {page}");
            is
        };
        let there = long("http://LO:3000/");
        let site = "https://example.com/?http://192.168.1.1/";
        for local in [
            "http://192.168.1.1/",
            "http://me:word@192.168.1.1:8080/a",
            "ws://10.0.0.1:1/",
            "http://172.16.0.1/",
            "http://172.31.255.255/",
            "http://169.254.169.254/latest",
            "http://100.64.0.1/",
            "http://100.127.1.1/",
            "http://0.1.2.3/",
            "http://[fd00::1]:3000/",
            "http://[fe80::1]/",
            "http://[::ffff:a00:1]/",
            "http://[::ffff:c0a8:101]/",
            "http://router/",
            "http://NAS:5000/",
            "http://printer.local./",
            "https://git.home.arpa/",
            "http://fritz.box/",
            "http://wiki.intranet/",
            "http://db.private:1/",
        ] {
            assert!(!is_let(local, site), "{local}");
            assert!(!is_let(local, "about:blank"), "{local}");
            for near in [local, "http://192.168.7.7/"] {
                assert!(is_let(local, near), "{local} {near}");
            }
            assert!(is_let_here(local, "http://localhost:3000/"), "{local}");
            // It is on another computer.
            assert!(!is_let_far(local, &there), "{local}");
            assert!(!is_let_far(local, "http://localhost:3000/"), "{local}");
        }
        for other in [
            "https://example.com/",
            "http://192.169.1.1/",
            "http://11.0.0.1/",
            "http://172.15.0.1/",
            "http://172.32.0.1/",
            "http://100.63.0.1/",
            "http://100.128.0.1/",
            "http://1.10.0.1/",
            "http://[2001:4860::1]/",
            "http://[::ffff:808:808]/",
            "https://example.com/?to=http://192.168.1.1/",
            "https://10.example.com/",
            "https://local.example.com/",
            "https://example.localnet/",
        ] {
            assert!(is_let(other, site), "{other}");
        }
        for own in [
            "http://localhost:3000/",
            "http://app.localhost/",
            "http://127.0.0.1/",
            "http://0.0.0.0:1/",
            "http://[::1]/",
            "http://[::ffff:7f00:1]/",
        ] {
            assert!(is_let_here(own, site), "{own}");
            assert!(!is_let_far(own, site), "{own}");
        }
    }

    #[test]
    fn the_lists_are_read_whole() {
        for (list, all) in [
            (include_str!("../../../../web-linux/own-hosts.h"), own()),
            (include_str!("../../../../web-linux/local-hosts.h"), local()),
        ] {
            let lines = list.lines().filter(|line| line.starts_with('"'));
            assert_eq!(lines.count(), all.len());
        }
        // WebKit's rules know no choice between words.
        assert!(!format!("{:?}{:?}", own(), local()).contains('|'));
    }
}
