use serde::de::DeserializeOwned;

pub fn rows<T: DeserializeOwned>(data: &'static str) -> impl Iterator<Item = T> {
    data.lines().map(|line| serde_json::from_str(line).unwrap())
}

#[track_caller]
pub fn all_match(failures: &[String]) {
    assert!(
        failures.is_empty(),
        "{} differ, the first:\n{}",
        failures.len(),
        failures[..failures.len().min(8)].join("\n")
    );
}
