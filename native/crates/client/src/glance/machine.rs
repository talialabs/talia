//! What kind of machine a server runs on, for the sign beside its name
//! (`resolveEnvironmentMachineKind`): the one chosen in the settings, else the one the server says.

use serde_json::Value;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Machine {
    #[default]
    Server,
    Cloud,
    Linux,
    Desktop,
    Laptop,
    MacMini,
    MacStudio,
}

impl Machine {
    /// Of a server's whole configuration. A kind that is not known counts as not said.
    #[must_use]
    pub fn of(config: &Value) -> Self {
        Self::read(&config["settings"]["environmentIcon"])
            .or_else(|| Self::read(&config["environment"]["platform"]["machine"]))
            .unwrap_or_default()
    }

    fn read(value: &Value) -> Option<Self> {
        Some(match value.as_str()? {
            "server" => Self::Server,
            "cloud" => Self::Cloud,
            "linux" => Self::Linux,
            "desktop" => Self::Desktop,
            "laptop" => Self::Laptop,
            "mac-mini" => Self::MacMini,
            "mac-studio" => Self::MacStudio,
            _ => return None,
        })
    }

    /// As the web app writes it.
    #[must_use]
    pub fn wire(self) -> &'static str {
        match self {
            Self::Server => "server",
            Self::Cloud => "cloud",
            Self::Linux => "linux",
            Self::Desktop => "desktop",
            Self::Laptop => "laptop",
            Self::MacMini => "mac-mini",
            Self::MacStudio => "mac-studio",
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    #[test]
    fn the_kind_is_the_one_the_web_app_would_draw() {
        let recorded: Value =
            serde_json::from_str(include_str!("../../tests/upstream/expected/machines.json"))
                .expect("recorded");
        let cases = recorded["cases"].as_array().expect("cases");
        assert!(cases.len() > 50, "{}", cases.len());
        for case in cases {
            let found = Machine::of(&case["config"]);
            assert_eq!(found.wire(), case["kind"], "{}", case["config"]);
        }
    }
}
