//! What the card of an annotation's chip shows (`ComposerPreviewAnnotationDetails`), and all of
//! the page that goes to the agent with it, which the card can unfold.

use serde_json::Value;

/// The card of one annotation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Card {
    /// The page's title, or its address.
    pub title: String,
    pub comment: String,
    /// "2 elements, 1 drawing".
    pub summary: String,
    /// The attachment its picture was stored as, once the message was sent.
    pub attachment: Option<String>,
    /// The name its picture has among what waits to be sent.
    pub picture: String,
    /// Every word of the record that the agent gets.
    pub told: String,
}

/// The card of a record; none for a record of another kind. `records` are those it came with.
#[must_use]
pub fn card(record: &Value, records: &[Value]) -> Option<Card> {
    if record["kind"] != "preview-annotation" {
        return None;
    }
    let text = |value: &Value| value.as_str().unwrap_or_default().trim().to_owned();
    let title = match text(&record["pageTitle"]) {
        title if title.is_empty() => text(&record["pageUrl"]),
        title => title,
    };
    let image = records.iter().find(|one| {
        !record["screenshotContextId"].is_null()
            && one["contextId"] == record["screenshotContextId"]
    });
    Some(Card {
        title,
        comment: text(&record["comment"]),
        summary: text(&record["targetSummary"]),
        attachment: image.and_then(|one| one["attachmentId"].as_str().map(str::to_owned)),
        picture: super::picture_name(record["annotationId"].as_str().unwrap_or_default()),
        told: told(record),
    })
}

/// The record's words, each under its name. Nothing of the page is left out.
fn told(record: &Value) -> String {
    let mut told = String::new();
    let mut say = |name: &str, value: &Value| {
        let words = match value {
            Value::String(words) => words.clone(),
            Value::Number(number) => number.to_string(),
            _ => return,
        };
        if words.trim().is_empty() {
            return;
        }
        let gap = if words.contains('\n') { "\n" } else { " " };
        told.push_str(&format!("{name}:{gap}{words}\n"));
    };
    say("Page", &record["pageUrl"]);
    say("Title", &record["pageTitle"]);
    say("Comment", &record["comment"]);
    say("Marked", &record["targetSummary"]);
    for element in record["elements"].as_array().into_iter().flatten() {
        say("Element", &element["tagName"]);
        say("Selector", &element["selector"]);
        say("Component", &element["componentName"]);
        say("File", &element["source"]["fileName"]);
        say("Function", &element["source"]["functionName"]);
        say("Line", &element["source"]["lineNumber"]);
        say("Column", &element["source"]["columnNumber"]);
        say("HTML", &element["htmlPreview"]);
        say("Styles", &element["styles"]);
    }
    for change in record["styleChanges"].as_array().into_iter().flatten() {
        say("Style change", change);
    }
    told
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_card_holds_every_word_of_the_page_that_goes_to_the_agent() {
        let record = json!({
            "kind": "preview-annotation", "annotationId": "a1", "screenshotContextId": "image_a1",
            "pageUrl": "http://here/", "pageTitle": "Harbour", "comment": "Bigger",
            "targetSummary": "1 element", "styleChanges": ["color: red → blue"],
            "elements": [{"tagName": "button", "selector": "#go", "componentName": "Go",
                "source": {"fileName": "go.tsx", "lineNumber": 6},
                "htmlPreview": "<button>\n  Go\n</button>", "styles": "display: block;"}],
        });
        let records = [json!({"contextId": "image_a1", "attachmentId": "at1"})];
        let card = card(&record, &records).expect("a card");
        assert_eq!(card.title, "Harbour");
        assert_eq!(card.comment, "Bigger");
        assert_eq!(card.attachment.as_deref(), Some("at1"));
        for words in [
            "#go",
            "go.tsx",
            "Line: 6",
            "<button>\n  Go",
            "display: block;",
            "red → blue",
        ] {
            assert!(card.told.contains(words), "{words}: {}", card.told);
        }
    }
}
