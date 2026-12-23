//! What the lines that a pull request changes are of (`PullRequestChangeBreakdown`), as the hover
//! over its size says it (`ChangeBreakdownGrid`).

use serde::Deserialize;

pub const BREAKDOWN: &str = "pullRequests.changeBreakdown";

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct Lines {
    pub additions: u64,
    pub deletions: u64,
}

/// The answer of [`BREAKDOWN`], where the host could tell.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct Breakdown {
    pub code: Lines,
    pub tests: Lines,
    pub mocks: Lines,
    pub generated: Lines,
    /// Not told by an older server.
    #[serde(default)]
    pub docs: Lines,
}

impl Breakdown {
    /// The kinds of file that something was changed in.
    #[must_use]
    pub fn rows(&self) -> Vec<(&'static str, Lines)> {
        let mut rows = vec![
            ("Code", self.code),
            ("Tests", self.tests),
            ("Mocks", self.mocks),
            ("Generated", self.generated),
            ("Docs", self.docs),
        ];
        rows.retain(|(_, lines)| *lines != Lines::default());
        rows
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_kind_without_changes_is_left_out_and_an_older_server_tells_of_no_docs() {
        let none = json!({"additions": 0, "deletions": 0});
        let answer = json!({"code": {"additions": 1200, "deletions": 4}, "tests": none,
            "mocks": none, "generated": {"additions": 0, "deletions": 2}});
        let read: Breakdown = serde_json::from_value(answer).unwrap();
        let names: Vec<&str> = read.rows().iter().map(|(name, _)| *name).collect();
        assert_eq!(names, ["Code", "Generated"]);
        let untold: Option<Breakdown> = serde_json::from_value(json!(null)).unwrap();
        assert_eq!(untold, None);
    }
}
