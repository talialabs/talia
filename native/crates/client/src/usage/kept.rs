//! What the usage page keeps of itself between visits and starts, in the shape of the web app's
//! `t3code:usage-page-preferences:v1`.

use serde_json::{Value, json};

use super::{PERIODS, Provider};

/// The key among this device's choices (`preferences::Device`).
pub const KEY: &str = "usagePagePreferences";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kept {
    /// `limits`, `cost` or `tokens`.
    pub metric: &'static str,
    pub days: u16,
    pub hidden: Vec<Provider>,
}

impl Default for Kept {
    fn default() -> Self {
        Self {
            metric: "limits",
            days: 30,
            hidden: Vec::new(),
        }
    }
}

impl Kept {
    /// What was kept; all of it as it comes when the metric or the period is not one there is,
    /// as the web app's schema has it. A provider this app does not know is passed over.
    #[must_use]
    pub fn read(kept: &Value) -> Self {
        let metric = ["limits", "cost", "tokens"]
            .into_iter()
            .find(|one| kept["metric"] == *one);
        let days = PERIODS
            .iter()
            .map(|&(days, _)| days)
            .find(|&days| kept["windowDays"] == days);
        let (Some(metric), Some(days)) = (metric, days) else {
            return Self::default();
        };
        let hidden = super::list(&kept["hiddenProviders"]);
        let hidden = Provider::ALL
            .into_iter()
            .filter(|one| hidden.iter().any(|key| key == one.key()))
            .collect();
        Self {
            metric,
            days,
            hidden,
        }
    }

    #[must_use]
    pub fn value(&self) -> Value {
        let hidden: Vec<&str> = self.hidden.iter().map(|one| one.key()).collect();
        json!({"metric": self.metric, "windowDays": self.days, "hiddenProviders": hidden})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_kept_reads_back_and_nonsense_is_the_start() {
        let kept = Kept {
            metric: "tokens",
            days: 7,
            hidden: vec![Provider::Claude, Provider::Pi],
        };
        assert_eq!(Kept::read(&kept.value()), kept);
        for bad in [
            Value::Null,
            json!({"metric": "cost"}),
            json!({"metric": "money", "windowDays": 7}),
            json!({"metric": "cost", "windowDays": 8}),
        ] {
            assert_eq!(Kept::read(&bad), Kept::default(), "{bad}");
        }
    }
}
