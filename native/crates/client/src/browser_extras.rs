//! The preview browser beyond its pictures: what a page asks for (files, a sign-in), what it hands
//! out (downloads), and what the "more" menu and the device toolbar send.
//!
//! The messages are the text ones of the tab's socket (`serverBrowserStream.ts`); the files
//! themselves go over HTTP, in [`crate::browser_files`].

use serde_json::{Value, json};
use url::form_urlencoded::Serializer;

use crate::client::Call;

/// A file the page downloaded and the server keeps for the tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Download {
    pub id: String,
    pub name: String,
    /// In bytes.
    pub size: u64,
}

/// The page's file picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chooser {
    /// Which offer an upload answers.
    pub id: String,
    pub multiple: bool,
    /// The input's `accept`, as the page wrote it.
    pub accept: String,
}

/// An HTTP sign-in the page's server asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignIn {
    pub challenge: String,
    pub message: String,
}

/// What a socket message says about files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said {
    Download(Download),
    Chooser(Chooser),
    /// The picker of this id is gone.
    ChooserClosed(String),
}

#[must_use]
pub fn said(message: &Value) -> Option<Said> {
    let words = |name: &str| message[name].as_str().map(str::to_owned);
    Some(match message["type"].as_str()? {
        "download" => Said::Download(Download {
            id: words("id")?,
            name: words("fileName")?,
            size: message["sizeBytes"].as_u64()?,
        }),
        "fileChooser" => Said::Chooser(Chooser {
            id: words("id")?,
            multiple: message["multiple"].as_bool()?,
            accept: words("accept")?,
        }),
        "fileChooserClosed" => Said::ChooserClosed(words("id")?),
        _ => return None,
    })
}

/// What a `control` message says of a sign-in: `None` for any other message, `Some(None)` when
/// none is asked for.
#[must_use]
pub fn sign_in(message: &Value) -> Option<Option<SignIn>> {
    if message["type"] != "control" {
        return None;
    }
    let dialog = &message["dialog"];
    Some(
        dialog["authChallengeId"]
            .as_str()
            .filter(|_| dialog["type"] == "auth")
            .map(|challenge| SignIn {
                challenge: challenge.to_owned(),
                message: dialog["message"].as_str().unwrap_or_default().to_owned(),
            }),
    )
}

/// The answer to a sign-in, for the socket. Without a name and password it is dismissed.
#[must_use]
pub fn answer_sign_in(challenge: &str, with: Option<(&str, &str)>) -> String {
    let mut value = json!({
        "type": "dialog",
        "accept": with.is_some(),
        "authChallengeId": challenge,
    });
    if let Some((username, password)) = with {
        value["username"] = username.into();
        value["password"] = password.into();
    }
    value.to_string()
}

fn path(route: &str, thread: &str, tab: &str, name: &str, id: &str) -> String {
    let query = Serializer::new(String::new())
        .append_pair("threadId", thread)
        .append_pair("tabId", tab)
        .append_pair(name, id)
        .finish();
    format!("/api/preview-stream/{route}?{query}")
}

/// Where a kept download is got.
#[must_use]
pub fn download_path(thread: &str, tab: &str, download: &str) -> String {
    path("download", thread, tab, "id", download)
}

/// Where the files for a picker go.
#[must_use]
pub fn upload_path(thread: &str, tab: &str, chooser: &str) -> String {
    path("upload", thread, tab, "chooser", chooser)
}

/// The endings a file dialog can be limited to. `None` when the page names kinds of files, such as
/// `image/*`, which a dialog cannot be told: then it offers every file.
#[must_use]
pub fn endings(accept: &str) -> Option<Vec<String>> {
    let endings: Option<Vec<String>> = accept
        .split(',')
        .map(str::trim)
        .filter(|one| !one.is_empty())
        .map(|one| {
            one.strip_prefix('.')
                .filter(|ending| !ending.is_empty())
                .map(str::to_ascii_lowercase)
        })
        .collect();
    endings.filter(|endings| !endings.is_empty())
}

/// `preview.adjust`: needs no control of the page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Adjust {
    Scheme(Scheme),
    Zoom(f64),
    HardReload,
    ClearCookies,
    ClearCache,
}

#[must_use]
pub fn adjust(thread: &str, tab: &str, change: Adjust) -> Call {
    let mut payload = json!({"threadId": thread, "tabId": tab});
    match change {
        Adjust::Scheme(scheme) => payload["colorScheme"] = scheme.word().into(),
        Adjust::Zoom(factor) => payload["zoomFactor"] = factor.into(),
        Adjust::HardReload => payload["hardReload"] = true.into(),
        Adjust::ClearCookies => payload["clear"] = "cookies".into(),
        Adjust::ClearCache => payload["clear"] = "cache".into(),
    }
    Call::change("preview.adjust", payload)
}

/// The colours a page is asked to use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scheme {
    #[default]
    System,
    Light,
    Dark,
}

impl Scheme {
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }

    fn word(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
}

/// `PREVIEW_ZOOM_LEVELS`.
pub const ZOOM_LEVELS: [f64; 17] = [
    0.25, 0.33, 0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0, 5.0,
];

/// The zoom one step from `now`, in or out.
#[must_use]
pub fn zoom_step(now: f64, inwards: bool) -> f64 {
    let at = ZOOM_LEVELS
        .iter()
        .position(|level| (level - now).abs() < 1e-9)
        // As if the page stood at 100%.
        .unwrap_or(7);
    let next = if inwards {
        (at + 1).min(ZOOM_LEVELS.len() - 1)
    } else {
        at.saturating_sub(1)
    };
    ZOOM_LEVELS[next]
}

/// The smallest and largest side of a page's size, and the largest area.
pub const SIDE: (u32, u32) = (240, 3840);
const AREA: u64 = 3840 * 2160;
const AREA_F: f64 = 3840.0 * 2160.0;

/// A size the server takes.
#[must_use]
pub fn takes(width: u32, height: u32) -> bool {
    let side = |side| (SIDE.0..=SIDE.1).contains(&side);
    side(width) && side(height) && u64::from(width) * u64::from(height) <= AREA
}

/// `PREVIEW_VIEWPORT_PRESETS`: id, name, width, height.
pub const PRESETS: [(&str, &str, u32, u32); 17] = [
    ("iphone-se", "iPhone SE", 375, 667),
    ("iphone-xr", "iPhone XR", 414, 896),
    ("iphone-12-pro", "iPhone 12 Pro", 390, 844),
    ("iphone-14-pro-max", "iPhone 14 Pro Max", 430, 932),
    ("pixel-7", "Pixel 7", 412, 915),
    ("samsung-galaxy-s8-plus", "Samsung Galaxy S8+", 360, 740),
    (
        "samsung-galaxy-s20-ultra",
        "Samsung Galaxy S20 Ultra",
        412,
        915,
    ),
    ("ipad-mini", "iPad Mini", 768, 1024),
    ("ipad-air", "iPad Air", 820, 1180),
    ("ipad-pro", "iPad Pro", 1024, 1366),
    ("surface-pro-7", "Surface Pro 7", 912, 1368),
    ("surface-duo", "Surface Duo", 540, 720),
    ("galaxy-z-fold-5", "Galaxy Z Fold 5", 344, 882),
    ("asus-zenbook-fold", "Asus Zenbook Fold", 853, 1280),
    ("samsung-galaxy-a51-71", "Samsung Galaxy A51/71", 412, 914),
    ("nest-hub", "Nest Hub", 1024, 600),
    ("nest-hub-max", "Nest Hub Max", 1280, 800),
];

/// The size a tab's page is given.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Viewport {
    /// Whatever room the panel has.
    #[default]
    Fill,
    Freeform(u32, u32),
    /// A device, which may be turned.
    Preset(String, u32, u32),
}

impl Viewport {
    #[must_use]
    pub fn read(value: &Value) -> Self {
        let side = |name: &str| value[name].as_u64().and_then(|side| side.try_into().ok());
        let (Some(width), Some(height)) = (side("width"), side("height")) else {
            return Self::Fill;
        };
        match (value["_tag"].as_str(), value["presetId"].as_str()) {
            (Some("freeform"), _) => Self::Freeform(width, height),
            (Some("preset"), Some(id)) => Self::Preset(id.to_owned(), width, height),
            _ => Self::Fill,
        }
    }

    #[must_use]
    pub fn size(&self) -> Option<(u32, u32)> {
        match *self {
            Self::Fill => None,
            Self::Freeform(width, height) | Self::Preset(_, width, height) => Some((width, height)),
        }
    }

    /// The device of the list it is, if it is one.
    #[must_use]
    pub fn preset(&self) -> Option<&'static str> {
        let Self::Preset(id, ..) = self else {
            return None;
        };
        let found = PRESETS.iter().find(|one| one.0 == id);
        found.map(|one| one.1)
    }

    /// Turned on its side.
    #[must_use]
    pub fn turned(&self) -> Self {
        match self.clone() {
            Self::Fill => Self::Fill,
            Self::Freeform(width, height) => Self::Freeform(height, width),
            Self::Preset(id, width, height) => Self::Preset(id, height, width),
        }
    }

    /// A device of the list, as it is held.
    #[must_use]
    pub fn of_preset(id: &str) -> Option<Self> {
        let (id, _, width, height) = PRESETS.iter().find(|one| one.0 == id)?;
        Some(Self::Preset((*id).to_owned(), *width, *height))
    }

    pub(crate) fn value(&self) -> Value {
        match self {
            Self::Fill => json!({"_tag": "fill"}),
            Self::Freeform(width, height) => {
                json!({"_tag": "freeform", "width": width, "height": height})
            }
            Self::Preset(id, width, height) => {
                json!({"_tag": "preset", "presetId": id, "width": width, "height": height})
            }
        }
    }
}

#[must_use]
pub fn resize(thread: &str, tab: &str, viewport: &Viewport) -> Call {
    let payload = json!({"threadId": thread, "tabId": tab, "viewport": viewport.value()});
    Call::change("preview.resize", payload)
}

/// What a tab's snapshot says of how its page is shown, and of the file it turned out to be.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shown {
    pub viewport: Viewport,
    pub scheme: Scheme,
    /// In hundredths; none said is 0.
    percent: u32,
    /// The tab's profile, of the two that are built in: the others are named in settings
    /// that the desktop app keeps.
    pub profile: Option<&'static str>,
    /// The id of a tab's profile that is not built in.
    pub made_profile: Option<String>,
    /// The address was a file, which was downloaded instead: its id and name.
    pub download: Option<(String, String)>,
}

impl Shown {
    #[must_use]
    pub fn read(snapshot: &Value) -> Self {
        let percent = snapshot["zoomFactor"]
            .as_f64()
            .map_or(0.0, |zoom| zoom * 100.0);
        Self {
            viewport: Viewport::read(&snapshot["viewport"]),
            scheme: match snapshot["colorScheme"].as_str() {
                Some("light") => Scheme::Light,
                Some("dark") => Scheme::Dark,
                _ => Scheme::System,
            },
            // A zoom of the list: small and positive.
            #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            percent: percent.round() as u32,
            profile: match snapshot["profileId"].as_str() {
                None | Some("default") => Some("Default"),
                Some("incognito") => Some("Incognito"),
                Some(_) => None,
            },
            made_profile: snapshot["profileId"]
                .as_str()
                .filter(|id| !matches!(*id, "default" | "incognito"))
                .map(str::to_owned),
            download: file(&snapshot["navStatus"]["download"]),
        }
    }

    #[must_use]
    pub fn zoom(&self) -> f64 {
        match self.percent {
            0 => 1.0,
            percent => f64::from(percent) / 100.0,
        }
    }
}

/// The `download` of a failed load.
#[must_use]
pub fn file(download: &Value) -> Option<(String, String)> {
    let words = |name: &str| download[name].as_str().map(str::to_owned);
    Some((words("id")?, words("fileName")?))
}

/// The size of a locked shape (`ratio` is width over height) when one side is typed: the web
/// app's `resizeAtAspectRatio`.
#[must_use]
pub fn held(ratio: f64, typed: u32, of_width: bool) -> (u32, u32) {
    // The typed side per one of the other.
    let k = if of_width { ratio } else { 1.0 / ratio };
    let (least, most) = (f64::from(SIDE.0), f64::from(SIDE.1));
    let least = least.max(least * k).ceil();
    let most = most.min(most * k).min((AREA_F * k).sqrt()).floor();
    let mut side = f64::from(typed).max(least).min(most);
    loop {
        let other = if of_width { side / ratio } else { side * ratio };
        // Both are within a side's bounds, or a step from them.
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let (side_now, other) = (side as u32, other.round() as u32);
        if u64::from(side_now) * u64::from(other) <= AREA || side <= least {
            return if of_width {
                (side_now, other)
            } else {
                (other, side_now)
            };
        }
        side -= 1.0;
    }
}

/// The lock kept for a size: the one chosen while the size still rounds to it, else the size's own.
#[must_use]
pub fn still_held(ratio: f64, width: u32, height: u32) -> f64 {
    let (w, h) = (f64::from(width), f64::from(height));
    let rounds = |a: f64, b: f64| (a.round() - b).abs() < 0.5;
    if rounds(w / ratio, h) || rounds(h * ratio, w) {
        ratio
    } else {
        w / h
    }
}

/// A size for a page from the room of the panel: within what the server takes.
#[must_use]
pub fn fitted(width: f64, height: f64) -> Viewport {
    let side = |side: f64| {
        // Held between the two bounds.
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let side = side.round().clamp(f64::from(SIDE.0), f64::from(SIDE.1)) as u32;
        side
    };
    let (width, mut height) = (side(width), side(height));
    while !takes(width, height) {
        height -= 1;
    }
    Viewport::Freeform(width, height)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_and_sign_ins_are_read_from_the_socket() {
        let download =
            json!({"type": "download", "id": "d1", "fileName": "a.csv", "sizeBytes": 12});
        assert_eq!(
            said(&download),
            Some(Said::Download(Download {
                id: "d1".into(),
                name: "a.csv".into(),
                size: 12
            }))
        );
        let chooser =
            json!({"type": "fileChooser", "id": "c", "multiple": true, "accept": ".csv,.TXT"});
        let Some(Said::Chooser(chooser)) = said(&chooser) else {
            panic!("a picker");
        };
        assert_eq!(
            endings(&chooser.accept),
            Some(vec!["csv".into(), "txt".into()])
        );
        assert_eq!(endings(".csv,image/*"), None);
        assert_eq!(endings(""), None);

        let asked = json!({"type": "control", "canOperate": true, "controller": "you",
            "dialog": {"type": "auth", "message": "Sign in to x", "defaultValue": "",
                "authChallengeId": "q"}});
        assert_eq!(
            sign_in(&asked),
            Some(Some(SignIn {
                challenge: "q".into(),
                message: "Sign in to x".into()
            }))
        );
        let alert = json!({"type": "control", "dialog": {"type": "alert", "message": "hi"}});
        assert_eq!(sign_in(&alert), Some(None));
        assert_eq!(sign_in(&download), None);
    }

    #[test]
    fn a_sign_in_is_answered_or_dismissed() {
        let with: Value = serde_json::from_str(&answer_sign_in("q", Some(("ann", "pw")))).unwrap();
        assert_eq!(
            with,
            json!({"type": "dialog", "accept": true, "authChallengeId": "q",
                "username": "ann", "password": "pw"})
        );
        let without: Value = serde_json::from_str(&answer_sign_in("q", None)).unwrap();
        assert_eq!(
            without,
            json!({"type": "dialog", "accept": false, "authChallengeId": "q"})
        );
    }

    #[test]
    fn the_paths_name_the_tab() {
        assert_eq!(
            download_path("th 1", "tab_1", "d&1"),
            "/api/preview-stream/download?threadId=th+1&tabId=tab_1&id=d%261"
        );
        assert_eq!(
            upload_path("t", "u", "c"),
            "/api/preview-stream/upload?threadId=t&tabId=u&chooser=c"
        );
    }

    #[test]
    fn zoom_goes_by_the_servers_steps() {
        assert_eq!(zoom_step(1.0, true), 1.1);
        assert_eq!(zoom_step(1.0, false), 0.9);
        assert_eq!(zoom_step(5.0, true), 5.0);
        assert_eq!(zoom_step(0.25, false), 0.25);
        assert_eq!(zoom_step(0.42, true), 1.1);
    }

    #[test]
    fn sizes_are_read_turned_and_sent() {
        let phone = Viewport::of_preset("iphone-se").expect("a device");
        assert_eq!(phone.preset(), Some("iPhone SE"));
        assert_eq!(phone.turned().size(), Some((667, 375)));
        let call = resize("t", "u", &phone);
        assert_eq!(call.method, "preview.resize");
        assert_eq!(Viewport::read(&call.payload["viewport"]), phone);
        assert_eq!(Viewport::read(&json!({"_tag": "fill"})), Viewport::Fill);
        assert!(takes(240, 3840));
        assert!(!takes(239, 500));
        assert!(!takes(3840, 2161));
        assert_eq!(
            adjust("t", "u", Adjust::ClearCache).payload["clear"],
            "cache"
        );
        assert_eq!(fitted(100.0, 700.4), Viewport::Freeform(240, 700));
        assert_eq!(fitted(3840.0, 3000.0), Viewport::Freeform(3840, 2160));
    }

    #[test]
    fn a_snapshot_says_how_the_page_is_shown() {
        let shown = Shown::read(&json!({
            "viewport": {"_tag": "preset", "presetId": "pixel-7", "width": 915, "height": 412},
            "colorScheme": "dark", "zoomFactor": 0.67, "profileId": "work",
            "navStatus": {"_tag": "LoadFailed", "download": {"id": "d", "fileName": "a.zip"}},
        }));
        assert_eq!(shown.viewport.preset(), Some("Pixel 7"));
        assert_eq!(shown.scheme, Scheme::Dark);
        assert_eq!(shown.zoom(), 0.67);
        assert_eq!(shown.profile, None);
        assert_eq!(shown.download, Some(("d".into(), "a.zip".into())));
        let plain = Shown::read(&json!({}));
        assert_eq!((plain.zoom(), plain.profile), (1.0, Some("Default")));
        assert_eq!(Shown::default().zoom(), 1.0);
    }

    #[test]
    fn a_locked_shape_follows_the_side_that_was_typed() {
        assert_eq!(held(0.5, 500, true), (500, 1000));
        assert_eq!(held(0.5, 500, false), (250, 500));
        // Held within the sides and the area.
        assert_eq!(held(0.5, 3000, true), (1920, 3840));
        assert_eq!(held(16.0 / 9.0, 3840, false), (3840, 2160));
        assert_eq!(held(1.0, 100, true), (240, 240));
        // A rounded size keeps the lock; another shape replaces it.
        let ratio = 390.0 / 844.0;
        assert!((still_held(ratio, 500, 1082) - ratio).abs() < 1e-12);
        assert!((still_held(ratio, 800, 800) - 1.0).abs() < 1e-12);
    }
}
