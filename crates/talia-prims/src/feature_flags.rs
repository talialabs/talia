//! `T3CODE_FEATURE_FLAGS` (upstream's `shared/FeatureFlags.ts`): one comma-separated list such
//! as `home_widgets,github_app_client_id=Iv23`, where a bare name turns a flag on.

use crate::js;

pub const VARIABLE: &str = "T3CODE_FEATURE_FLAGS";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FeatureFlags {
    pub secret_providers: bool,
    pub home_widgets: bool,
    pub github_app_client_id: Option<String>,
}

/// A switch with a value that is no switch. Upstream then turns every flag off and says so.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("Ignoring invalid T3CODE_FEATURE_FLAGS; every flag is off.")]
pub struct InvalidFlags;

/// The words of Effect's `Config.Boolean`. An empty value is as good as none.
fn switch(value: &str) -> Result<bool, InvalidFlags> {
    match value {
        "true" | "yes" | "on" | "1" | "y" => Ok(true),
        "" | "false" | "no" | "off" | "0" | "n" => Ok(false),
        _ => Err(InvalidFlags),
    }
}

/// The flags of the list; a later entry of a name wins.
///
/// # Errors
///
/// When `secret_providers` or `home_widgets` has a value that is neither on nor off.
pub fn parse(list: Option<&str>) -> Result<FeatureFlags, InvalidFlags> {
    let (mut secrets, mut widgets, mut app) = ("", "", "");
    for entry in list.unwrap_or_default().split(',') {
        let (name, value) = entry.split_once('=').unwrap_or((entry, "true"));
        let value = js::trim(value);
        match js::trim(name) {
            "secret_providers" => secrets = value,
            "home_widgets" => widgets = value,
            "github_app_client_id" => app = value,
            _ => {}
        }
    }
    Ok(FeatureFlags {
        secret_providers: switch(secrets)?,
        home_widgets: switch(widgets)?,
        github_app_client_id: (!app.is_empty()).then(|| app.to_owned()),
    })
}
