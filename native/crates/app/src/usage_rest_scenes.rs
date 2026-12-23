//! Made-up prices for pictures and tests of the usage page.

use serde_json::{Value, json};
use talia_native_client::connection::State as Connection;

use crate::app::App;
use crate::app::usage::{Breakdown, Metric};
use crate::usage_scenes;

/// Own prices and a mapping, on a server that can map.
pub fn configure(app: &mut App, settings: &Value) {
    if let Some(main) = app.main_mut() {
        main.view.connection = Connection::Connected { failures: 0 };
        main.configured(&json!({"type": "snapshot", "config": {
            "environment": {"capabilities": {"usageModelAliases": true}},
            "providers": [], "settings": settings}}));
    }
}

#[must_use]
pub fn settings() -> Value {
    json!({
        "providerInstances": {},
        "usagePriceOverrides": {"gpt-6-sol": {"inputCostPerMillionTokens": 1.25,
            "outputCostPerMillionTokens": 10, "cacheReadCostPerMillionTokens": 0.125}},
        "usageModelAliases": {"claude-sonnet-5-5": "claude-opus-5-5"},
    })
}

/// The dialog "Custom model prices" over the figures.
pub fn prices(app: &mut App, dark: bool) {
    usage_scenes::page(app, dark, Metric::Cost, Breakdown::Model);
    configure(app, &settings());
    if let Some(main) = app.main_mut() {
        usage_scenes::session(main);
        main.open_prices(Some("claude-opus-5-5"));
    }
}
