//! Against the web app's own code on made-up answers (`tests/upstream/open_vsx.mjs`).

use std::collections::HashMap;

use base64::Engine as _;
use serde::Deserialize;
use url::Url;

use super::*;

/// Address to status, body in base64 and the length it says.
type Pages = HashMap<String, (u16, String, Option<u64>)>;

/// Id, collection, name, publisher, description, downloads, source and version.
type Hit = (
    String,
    String,
    String,
    String,
    String,
    f64,
    Option<String>,
    String,
);

#[derive(Deserialize)]
struct Searched {
    pages: Pages,
    query: String,
    found: Vec<Hit>,
}

#[derive(Deserialize)]
struct Imported {
    label: String,
    pages: Pages,
    themes: Option<Vec<String>>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct Expected {
    search: Searched,
    imports: Vec<Imported>,
}

fn expected() -> Expected {
    let text = include_str!("../../../tests/upstream/expected/open_vsx.json");
    serde_json::from_str(text).expect("the expected answers")
}

struct Recorded(Pages);

impl Web for Recorded {
    async fn ask(&self, url: Url, head: bool, most: u64) -> Result<Answer, Trouble> {
        let Some((status, body, length)) = self.0.get(url.as_str()) else {
            return Ok(Answer {
                ok: false,
                length: None,
                body: Vec::new(),
            });
        };
        let body = base64::engine::general_purpose::STANDARD.decode(body);
        let body = if head {
            Vec::new()
        } else {
            body.expect("base64")
        };
        if body.len() as u64 > most {
            return Err(Trouble::TooLarge);
        }
        Ok(Answer {
            ok: *status == 200,
            length: *length,
            body,
        })
    }
}

#[tokio::test]
async fn a_search_offers_what_the_web_app_offers() {
    let expected = expected().search;
    let web = Recorded(expected.pages);
    let found = search(&web, &expected.query, Sort::Rating).await;
    let found: Vec<_> = found
        .expect("a search")
        .into_iter()
        .map(|one| {
            (
                one.id,
                one.collection_id,
                one.name,
                one.publisher,
                one.description,
                one.downloads,
                one.source,
                one.version,
            )
        })
        .collect();
    assert_eq!(found, expected.found);
}

#[tokio::test]
async fn an_extension_gives_the_themes_the_web_app_makes_of_it() {
    for case in expected().imports {
        let address = |end: &str| {
            Url::parse(&format!("https://open-vsx.org/api/pub/good/{end}")).expect("an address")
        };
        let extension = Extension {
            id: "pub.good".to_owned(),
            collection_id: "open-vsx:pub.good".to_owned(),
            name: "Good Themes".to_owned(),
            publisher: "pub".to_owned(),
            description: String::new(),
            downloads: 0.0,
            source: None,
            version: "1.2.0".to_owned(),
            license: "MIT".to_owned(),
            manifest: address("m"),
            checksum: address("s"),
            package: address("d"),
        };
        let got = import(&Recorded(case.pages), &extension).await;
        match got {
            Ok(themes) => {
                let written: Vec<String> = themes.iter().map(Theme::file).collect();
                assert_eq!(Some(written), case.themes, "{}", case.label);
            }
            Err(failure) => assert_eq!(Some(failure.words), case.error, "{}", case.label),
        }
    }
}

#[test]
fn a_text_mate_theme_gives_its_rules() {
    let source = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>name</key><string>Night</string>
  <!-- the rules -->
  <key>settings</key>
  <array>
    <dict><key>settings</key><dict><key>foreground</key><string>#eeeeee</string></dict></dict>
    <dict>
      <key>scope</key><string>comment, a &amp; b &#x41;</string>
      <key>settings</key><dict><key>fontStyle</key><string></string></dict>
    </dict>
  </array>
</dict></plist>"#;
    let rules = plist::token_rules(source).expect("rules");
    assert_eq!(rules[0]["settings"]["foreground"], "#eeeeee");
    assert_eq!(rules[1]["scope"], "comment, a & b A");
    assert_eq!(rules[1]["settings"]["fontStyle"], "");
    assert_eq!(plist::token_rules("<plist><dict></plist>"), None);
    assert_eq!(plist::token_rules("not xml"), None);
    let deep = "<array>".repeat(100_000);
    assert_eq!(plist::token_rules(&format!("<plist>{deep}")), None);
}

#[test]
fn a_collection_takes_the_place_of_the_one_before_it() {
    let theme = |id: &str, of: Option<&str>| {
        let mut one = crate::themes::built_in()[0].clone();
        id.clone_into(&mut one.id);
        one.collection = of.map(|of| (of.to_owned(), "Pack".to_owned()));
        one
    };
    let held = [
        theme("mine", None),
        theme("old-a", Some("open-vsx:a.b")),
        theme("other", None),
        theme("old-b", Some("open-vsx:a.b")),
    ];
    let library: Vec<Value> = held.iter().map(Theme::value).collect();
    let new = [theme("new", Some("open-vsx:a.b"))];
    let next = replaced(&library, "open-vsx:a.b", &new).expect("replaced");
    let ids: Vec<&str> = next.iter().filter_map(|one| one["id"].as_str()).collect();
    assert_eq!(ids, ["mine", "new", "other"]);
    let clash = [theme("mine", Some("open-vsx:a.b"))];
    assert!(replaced(&library, "open-vsx:a.b", &clash).is_err());
    assert_eq!(downloads_words(950.0), "950");
    assert_eq!(downloads_words(1_234.0), "1.2K");
    assert_eq!(downloads_words(999_999.0), "1M");
}

/// A package of files that are not packed.
fn package_of(files: &[(String, String)]) -> Vec<u8> {
    let (mut held, mut listed) = (Vec::new(), Vec::new());
    for (name, text) in files {
        let at = u32::try_from(held.len()).expect("small");
        let sizes = [u32::try_from(text.len()).expect("small"); 2];
        let name = format!("extension/{name}");
        let length = u16::try_from(name.len()).expect("short");
        held.extend(0x0403_4b50_u32.to_le_bytes());
        held.extend([0; 26]);
        held.extend(text.bytes());
        listed.extend(0x0201_4b50_u32.to_le_bytes());
        listed.extend([0; 16]);
        listed.extend(sizes.iter().flat_map(|one| one.to_le_bytes()));
        listed.extend(length.to_le_bytes());
        listed.extend([0; 12]);
        listed.extend(at.to_le_bytes());
        listed.extend(name.bytes());
    }
    let (start, size) = (held.len(), listed.len());
    held.extend(listed);
    held.extend(0x0605_4b50_u32.to_le_bytes());
    held.extend([0; 8]);
    for one in [size, start] {
        held.extend(u32::try_from(one).expect("small").to_le_bytes());
    }
    held.extend([0; 2]);
    held
}

/// Themes that each include the file before them, `named` of them told by the manifest.
fn chain(files: usize, named: &[usize]) -> Vec<u8> {
    let listed: Vec<Value> = named
        .iter()
        .map(|at| serde_json::json!({"label": format!("T{at}"), "path": format!("./f{at}.json")}))
        .collect();
    let manifest = serde_json::json!({
        "publisher": "pub", "name": "good", "version": "1.2.0", "license": "MIT",
        "contributes": {"themes": listed},
    });
    let mut all = vec![("package.json".to_owned(), manifest.to_string())];
    for at in 0..files {
        let mut theme = serde_json::json!({
            "colors": {"editor.background": "#000000"},
            "tokenColors": [
                vec![0; 1_000],
                {"scope": "comment", "settings": {"foreground": format!("#0000{at:02x}")}},
            ],
        });
        if at > 0 {
            theme["include"] = Value::String(format!("./f{}.json", at - 1));
        }
        all.push((format!("f{at}.json"), theme.to_string()));
    }
    package_of(&all)
}

fn pub_good() -> Extension {
    let mut extension = Extension::made_up("pub", "good", "", 0.0);
    extension.version = "1.2.0".to_owned();
    extension.license = "MIT".to_owned();
    extension
}

#[test]
fn a_chain_of_includes_is_as_long_as_one_theme_may_have() {
    // Every theme is read with its own chain: the later one's last rule wins.
    let made = package::themes(&chain(8, &[3, 7]), &pub_good()).expect("two themes");
    let written: Vec<String> = made.iter().map(Theme::file).collect();
    assert_eq!(written.len(), 2);
    assert!(written[0].contains("#000003") && !written[0].contains("#000007"));
    assert!(written[1].contains("#000007"));

    // Themes that go on where another one ended would hold the whole package once per theme.
    let longer = package::themes(&chain(15, &[7, 14]), &pub_good());
    assert!(longer.is_err());
}

#[test]
fn what_is_read_again_counts_again() {
    let manifest = |times: usize| {
        let one = serde_json::json!({"label": "T", "path": "./f.json"});
        let manifest = serde_json::json!({
            "publisher": "pub", "name": "good", "version": "1.2.0", "license": "MIT",
            "contributes": {"themes": vec![one; times]},
        });
        ("package.json".to_owned(), manifest.to_string())
    };
    // A file of 200 KB that is not packed.
    let theme = serde_json::json!({
        "colors": {"editor.background": "#000000"}, "rest": "a".repeat(200 * 1024),
    });
    let theme = ("f.json".to_owned(), theme.to_string());
    let read = |times| {
        let package = package_of(&[manifest(times), theme.clone()]);
        package::themes(&package, &pub_good()).map(|themes| themes.len())
    };
    assert_eq!(read(10).ok(), Some(10));
    assert!(read(40).is_err());
}

#[test]
fn of_a_rule_only_what_colours_code_is_kept() {
    let junk = serde_json::json!({
        "scope": ["comment", 1, [2]], "name": [0, 0],
        "settings": {"foreground": "#fff", "fontStyle": [1], "background": [0, 0]},
    });
    let kept = serde_json::json!({
        "scope": ["comment"], "settings": {"foreground": "#fff", "fontStyle": null},
    });
    assert_eq!(package::rule(&junk), Some(kept));
    assert_eq!(package::rule(&serde_json::json!([0, 0])), None);
}

/// A registry that never sends what it is asked for.
struct Never;

impl Web for Never {
    async fn ask(&self, _: Url, _: bool, _: u64) -> Result<Answer, Trouble> {
        std::future::pending().await
    }
}

#[tokio::test(start_paused = true)]
async fn an_import_ends_after_two_minutes_or_with_whoever_waits_for_it() {
    let extension = pub_good();
    let began = tokio::time::Instant::now();
    let ended = import(&Never, &extension).await.expect_err("no package");
    assert_eq!(
        ended.words,
        "Open VSX took too long to send this theme. Try again."
    );
    assert_eq!(began.elapsed().as_secs(), 120);

    let began = tokio::time::Instant::now();
    let (waits, left) = waiting();
    let closed = async {
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        drop(waits);
    };
    let (ended, ()) = futures_util::future::join(wanted(&Never, &extension, left), closed).await;
    assert!(ended.is_err());
    assert_eq!(began.elapsed().as_secs(), 3);
}

#[test]
fn the_registrys_words_are_one_short_line_each() {
    let file = "https://open-vsx.org/x";
    let detail = serde_json::json!({
        "namespace": "pub", "name": "good", "version": "1", "license": "MIT",
        "displayName": "W".repeat(200_000),
        "description": format!("a\nb\u{202e}c\u{7} \u{2066}d {}", "e ".repeat(100_000)),
        "downloadCount": 1e300,
        "repository": "https://github.com@evil.example/night",
        "homepage": "https://xn--gthub-n4a.example/night",
        "files": {"manifest": file, "sha256": file, "download": file},
    });
    let found = extension(&detail).expect("read").expect("offered");
    assert_eq!(found.name, "W".repeat(100));
    assert_eq!(found.publisher, "pub");
    assert!(found.description.starts_with("a bc d e e"));
    assert!(found.description.chars().count() <= 300);
    assert_eq!(downloads_words(found.downloads), "999B");
    // An address with a name before its host is none; the next is taken, and its host is told.
    assert_eq!(
        found.source_host().as_deref(),
        Some("xn--gthub-n4a.example")
    );
}
