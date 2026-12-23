//! A route of axum whose handler takes the body as a parameter has read all of
//! it before its first line runs, so before it knows who sends it. A stranger
//! then sends what is meant for people who are signed in, and one of those with
//! a slow line is cut off like a stranger. Handlers take the `Request`, or its
//! `Parts` and `Body`, check the credential and read then.

use std::path::Path;

use crate::defaults::sources;

/// What axum makes of a body.
const EXTRACTORS: &[&str] = &[
    "Bytes",
    "Form",
    "Json",
    "Multipart",
    "RawForm",
    "String",
    "BytesMut",
];

/// What makes a route of a closure or a function.
const ROUTES: &[&str] = &["any", "delete", "get", "on", "patch", "post", "put"];

/// The parameter list that `text` starts with, up to its closing `end`.
fn parameters(text: &str, end: char) -> &str {
    let mut depth = 0;
    for (at, char) in text.char_indices() {
        match char {
            _ if char == end && depth == 0 => return &text[..at],
            '(' | '[' | '{' | '<' => depth += 1,
            ')' | ']' | '}' | '>' => depth -= 1,
            _ => {}
        }
    }
    text
}

/// The type of a parameter that takes the body.
fn takes_the_body(parameters: &str) -> Option<&str> {
    // `Json(input): Json<Input>` and `body: axum::body::Bytes` alike.
    parameters.split(": ").skip(1).find_map(|kind| {
        let kind = kind.split([',', '<', ')', '|', '\n', ' ']).next()?;
        let name = kind.rsplit("::").next()?;
        EXTRACTORS.contains(&name).then_some(name)
    })
}

/// The handlers of a file that take the body, as closures in a route or as
/// functions a route may name.
fn eager(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    for (at, _) in text.match_indices('|') {
        let before = text[..at].trim_end().trim_end_matches("move").trim_end();
        let route = ROUTES.iter().any(|name| {
            before
                .strip_suffix('(')
                .and_then(|before| before.strip_suffix(name))
                .is_some_and(|before| !before.ends_with(|c: char| c.is_alphanumeric() || c == '_'))
        });
        if route {
            found.extend(takes_the_body(parameters(&text[at + 1..], '|')));
        }
    }
    let handler = |rest: &str| -> bool {
        let name = rest.split(['(', '<']).next().unwrap_or_default();
        ROUTES
            .iter()
            .any(|route| text.contains(&format!("{route}({name})")))
    };
    for (at, head) in text.match_indices("async fn ") {
        let rest = &text[at + head.len()..];
        if let Some(open) = rest.find('(').filter(|_| handler(rest)) {
            found.extend(takes_the_body(parameters(&rest[open + 1..], ')')));
        }
    }
    found
}

#[test]
fn no_route_reads_a_body_before_it_knows_who_sends_it() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates/");
    let mut files = Vec::new();
    for entry in std::fs::read_dir(crates).expect("the crates").flatten() {
        sources(&entry.path().join("src"), &mut files);
    }
    let (mut routes, mut wrong) = (0, Vec::new());
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        // The servers that tests make up may do as they like.
        let text = text.split("#[cfg(test)]").next().unwrap_or_default();
        if !text.contains("axum::") || file.ends_with("tests.rs") {
            continue;
        }
        routes += usize::from(text.contains("axum::routing"));
        let path = file.strip_prefix(crates).unwrap_or(&file).display();
        for kind in eager(text) {
            wrong.push(format!(
                "a handler in crates/{path} takes the body as {kind}: take the Request, check who \
                 sends it and read then"
            ));
        }
    }
    assert!(routes > 5, "{routes}: the routes are not where this looks");
    assert!(wrong.is_empty(), "\nsource rules: {}", wrong.join("; "));
}

#[test]
fn a_handler_that_takes_the_body_is_found() {
    let closure = "post(move |parts: Parts, body: Bytes| {})";
    assert_eq!(eager(closure), ["Bytes"]);
    let lines = "post(\n    move |State(a): State<A>, Json(input): axum::Json<Input>| async {})";
    assert_eq!(eager(lines), ["Json"]);
    let named = "async fn save(parts: Parts, text: String) {}\npost(save)";
    assert_eq!(eager(named), ["String"]);
    let good = "post(move |request: Request| {}) get(|| async {}) target(|text: String| {})\n\
                async fn save(text: String) {}";
    assert_eq!(eager(good), Vec::<&str>::new());
}
