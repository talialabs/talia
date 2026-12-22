//! The pictures and files of a sent message, as the web app shows them.

use serde_json::{Value, json};

use crate::client::Call;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attached {
    pub id: String,
    pub name: String,
    pub picture: bool,
    /// In bytes.
    pub size: u64,
}

/// What a message carries, as the server stores it.
#[must_use]
pub fn attached(stored: &[Value]) -> Vec<Attached> {
    stored
        .iter()
        .filter_map(|one| {
            Some(Attached {
                id: one["id"].as_str()?.to_owned(),
                name: one["name"].as_str().unwrap_or_default().to_owned(),
                picture: one["type"] == "image",
                size: one["sizeBytes"].as_u64().unwrap_or_default(),
            })
        })
        .collect()
}

/// Asks where an attachment can be got; [`address`] reads the answer.
#[must_use]
pub fn ask(attachment: &str) -> Call {
    let resource = json!({"_tag": "attachment", "attachmentId": attachment});
    Call::read("assets.createUrl", json!({ "resource": resource }))
}

/// The path on the server, with what allows getting it.
#[must_use]
pub fn address(answer: &Value) -> Option<&str> {
    answer["relativeUrl"].as_str()
}

/// `formatBytes`: two places under 10, one under 100, none above.
#[must_use]
pub fn bytes(size: u64) -> String {
    if size < 1024 {
        return format!("{size} B");
    }
    #[expect(clippy::cast_precision_loss, reason = "shown with three digits")]
    let mut next = size as f64 / 1024.0;
    let mut unit = 0;
    loop {
        let (rounded, places) = [(100.0, 2, 10.0), (10.0, 1, 100.0)]
            .into_iter()
            .map(|(scale, places, below)| ((next * scale).round() / scale, places, below))
            .find(|(rounded, _, below)| rounded < below)
            .map_or((next.round(), 0), |(rounded, places, _)| (rounded, places));
        if rounded < 1024.0 || unit == 3 {
            return format!("{rounded:.places$} {}", ["KB", "MB", "GB", "TB"][unit]);
        }
        next /= 1024.0;
        unit += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_size_is_written_as_the_web_app_writes_it() {
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(1023), "1023 B");
        assert_eq!(bytes(1024), "1.00 KB");
        assert_eq!(bytes(20 * 1024 + 512), "20.5 KB");
        assert_eq!(bytes(300 * 1024), "300 KB");
        assert_eq!(bytes(1_048_200), "1.00 MB");
    }

    #[test]
    fn pictures_and_files_are_told_apart() {
        let stored = [
            json!({"type": "image", "id": "a", "name": "shot.png", "sizeBytes": 12}),
            json!({"type": "file", "id": "b", "name": "log.csv", "sizeBytes": 2048}),
        ];
        let read = attached(&stored);
        assert_eq!(
            read.iter().map(|one| one.picture).collect::<Vec<_>>(),
            [true, false]
        );
        assert_eq!(ask("a").payload["resource"]["attachmentId"], "a");
    }
}
