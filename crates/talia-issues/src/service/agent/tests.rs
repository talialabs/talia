//! URL parsing against upstream's; `tests/upstream/record.sh issue_urls`
//! records it.

use serde_json::{Value, json};
use url::Url;

use super::{Link, on_known_host, on_path, on_standalone};

const RECORDED: &str = include_str!("../../../tests/upstream/expected/issue_urls.json");

fn git(link: Option<Link>) -> Value {
    match link {
        Some(link) => json!({ "host": link.host, "scope": link.scope, "key": link.key }),
        None => Value::Null,
    }
}

#[test]
fn issue_urls_are_read_as_upstream_reads_them() {
    let cases: Vec<Value> = serde_json::from_str(RECORDED).expect("the recorded cases");
    for case in &cases {
        let url = Url::parse(case["url"].as_str().expect("a url")).expect("it parses");
        assert_eq!(git(on_known_host(&url)), case["known"], "{url}");
        assert_eq!(git(on_path(&url, "github")), case["vouched"], "{url}");
        assert_eq!(git(on_path(&url, "forgejo")), case["forgejo"], "{url}");
        let standalone = on_standalone(&url).map_or(Value::Null, |link| {
            json!({
                "host": link.host, "workspace": link.workspace,
                "scope": link.scope, "key": link.key,
            })
        });
        assert_eq!(standalone, case["standalone"], "{url}");
    }
    assert!(cases.len() > 100);
}
