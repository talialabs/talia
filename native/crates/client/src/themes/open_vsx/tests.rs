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
