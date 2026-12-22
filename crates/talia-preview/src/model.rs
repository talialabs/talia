//! The contract's preview types (`packages/contracts/src/preview.ts`), with the
//! keys in the order upstream writes them.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::address::AddressError;

/// `_tag` first, as upstream writes it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "_tag")]
pub enum NavStatus {
    Idle,
    Loading {
        url: String,
        title: String,
    },
    Success {
        url: String,
        title: String,
    },
    LoadFailed {
        url: String,
        title: String,
        code: i64,
        description: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        download: Option<Download>,
    },
}

impl NavStatus {
    #[must_use]
    pub fn url(&self) -> Option<&str> {
        match self {
            Self::Idle => None,
            Self::Loading { url, .. }
            | Self::Success { url, .. }
            | Self::LoadFailed { url, .. } => Some(url),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Download {
    pub id: String,
    #[serde(rename = "fileName")]
    pub file_name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "_tag", rename_all = "lowercase")]
pub enum Viewport {
    #[default]
    Fill,
    Freeform {
        width: u32,
        height: u32,
    },
    Preset {
        width: u32,
        height: u32,
        #[serde(rename = "presetId")]
        preset_id: String,
    },
}

const PRESETS: [&str; 25] = [
    "iphone-se",
    "iphone-xr",
    "iphone-12-pro",
    "iphone-14-pro-max",
    "pixel-7",
    "samsung-galaxy-s8-plus",
    "samsung-galaxy-s20-ultra",
    "ipad-mini",
    "ipad-air",
    "ipad-pro",
    "surface-pro-7",
    "surface-duo",
    "galaxy-z-fold-5",
    "asus-zenbook-fold",
    "samsung-galaxy-a51-71",
    "nest-hub",
    "nest-hub-max",
    "desktop-1920x1080",
    "desktop-1440x900",
    "laptop-1366x768",
    "laptop-1280x800",
    "ipad-pro-11",
    "iphone-15-pro",
    "pixel-8",
    "galaxy-s24",
];

/// The presets one can ask for, as they are drawn upright
/// (`PREVIEW_VIEWPORT_PRESETS`).
const PRESET_SIZES: [(&str, u32, u32); 17] = [
    ("iphone-se", 375, 667),
    ("iphone-xr", 414, 896),
    ("iphone-12-pro", 390, 844),
    ("iphone-14-pro-max", 430, 932),
    ("pixel-7", 412, 915),
    ("samsung-galaxy-s8-plus", 360, 740),
    ("samsung-galaxy-s20-ultra", 412, 915),
    ("ipad-mini", 768, 1024),
    ("ipad-air", 820, 1180),
    ("ipad-pro", 1024, 1366),
    ("surface-pro-7", 912, 1368),
    ("surface-duo", 540, 720),
    ("galaxy-z-fold-5", 344, 882),
    ("asus-zenbook-fold", 853, 1280),
    ("samsung-galaxy-a51-71", 412, 914),
    ("nest-hub", 1024, 600),
    ("nest-hub-max", 1280, 800),
];

impl Viewport {
    #[must_use]
    pub fn preset_size(preset: &str) -> Option<(u32, u32)> {
        PRESET_SIZES
            .iter()
            .find(|(id, _, _)| *id == preset)
            .map(|(_, width, height)| (*width, *height))
    }

    /// The sides a fixed viewport has, or `None` when it fills the panel.
    #[must_use]
    pub fn size(&self) -> Option<(u32, u32)> {
        match *self {
            Self::Fill => None,
            Self::Freeform { width, height } | Self::Preset { width, height, .. } => {
                Some((width, height))
            }
        }
    }

    /// The limits of the contract's schema.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        let sides = |width: u32, height: u32| {
            (240..=3840).contains(&width)
                && (240..=3840).contains(&height)
                && u64::from(width) * u64::from(height) <= 3840 * 2160
        };
        match self {
            Self::Fill => true,
            Self::Freeform { width, height } => sides(*width, *height),
            Self::Preset {
                width,
                height,
                preset_id,
            } => sides(*width, *height) && PRESETS.contains(&preset_id.as_str()),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ColorScheme {
    #[default]
    System,
    Light,
    Dark,
}

/// The steps the contract allows.
pub const ZOOM_LEVELS: [f64; 17] = [
    0.25, 0.33, 0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0, 5.0,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Runtime {
    Desktop,
    Server,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RevealRequest {
    pub id: String,
    pub force: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub thread_id: String,
    pub tab_id: String,
    pub nav_status: NavStatus,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub viewport: Viewport,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color_scheme: Option<ColorScheme>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zoom_factor: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime: Option<Runtime>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub headless: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub automation_owner: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reveal: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reveal_request: Option<RevealRequest>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opener_tab_id: Option<String>,
    pub updated_at: String,
}

/// What a viewer is asked to do with a tab beside showing it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Clear {
    Cookies,
    Cache,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Adjustment {
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hard_reload: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clear: Option<Clear>,
}

impl Adjustment {
    fn is_empty(&self) -> bool {
        !self.hard_reload && self.clear.is_none()
    }

    pub(crate) fn some(self) -> Option<Self> {
        (!self.is_empty()).then_some(self)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub thread_id: String,
    pub tab_id: String,
    pub created_at: String,
    pub server_epoch: String,
    pub revision: u64,
    #[serde(flatten)]
    pub body: EventBody,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(
    tag = "type",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub enum EventBody {
    Opened {
        snapshot: Box<Snapshot>,
    },
    Navigated {
        snapshot: Box<Snapshot>,
    },
    Resized {
        snapshot: Box<Snapshot>,
        #[serde(skip_serializing_if = "Option::is_none")]
        request: Option<Adjustment>,
    },
    Failed {
        url: String,
        title: String,
        code: i64,
        description: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        download: Option<Download>,
        can_go_back: bool,
        can_go_forward: bool,
    },
    Closed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ListResult {
    pub sessions: Vec<Snapshot>,
    pub server_epoch: String,
    pub revision: u64,
}

impl ListResult {
    #[must_use]
    pub fn to_value(&self) -> Value {
        json!({
            "sessions": self.sessions,
            "serverEpoch": self.server_epoch,
            "revision": self.revision,
        })
    }
}

/// The errors of the preview's calls.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum PreviewError {
    #[error("Unknown preview session: thread={thread_id}, tab={tab_id}")]
    SessionLookup { thread_id: String, tab_id: String },
    #[error(transparent)]
    InvalidUrl(#[from] AddressError),
    #[error("Take control of the server browser and use its viewer controls.")]
    ControlRequired { tab_id: String },
}

impl PreviewError {
    /// As it goes over the wire.
    #[must_use]
    pub fn to_value(&self) -> Value {
        match self {
            Self::SessionLookup { thread_id, tab_id } => json!({
                "_tag": "PreviewSessionLookupError",
                "threadId": thread_id,
                "tabId": tab_id,
            }),
            Self::InvalidUrl(error) => {
                let mut value = json!({
                    "_tag": "PreviewInvalidUrlError",
                    "inputLength": error.input_length,
                    "reason": error.reason.as_str(),
                });
                if let Some(protocol) = &error.protocol {
                    value["protocol"] = protocol.as_str().into();
                }
                value["cause"] = json!({
                    "name": "PreviewUrlNormalizationError",
                    "message": error.to_string(),
                });
                value
            }
            Self::ControlRequired { tab_id } => json!({
                "_tag": "PreviewControlRequiredError",
                "tabId": tab_id,
            }),
        }
    }
}
