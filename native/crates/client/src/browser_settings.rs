//! The browser settings of this device, by their keys in the web app's client settings, and what
//! each one does: what a new tab is given, what the address bar searches, and what a recording is
//! made with.

pub mod profiles;

use std::sync::OnceLock;

use serde_json::{Value, json};
use url::Url;

use crate::browser_extras::{self, PRESETS, Scheme, Viewport};
use crate::client::Call;
use crate::preferences::Device;

pub const VIEWPORT: &str = "browserDefaultViewport";
pub const ZOOM: &str = "browserDefaultZoomFactor";
pub const APPEARANCE: &str = "browserDefaultAppearance";
pub const FRAME_RATE: &str = "browserRecordingFrameRate";
pub const KEY_PRESSES: &str = "browserRecordingShowKeyPresses";
pub const MOUSE_PRESSES: &str = "browserRecordingShowMousePresses";
pub const ENGINE: &str = "browserSearchEngine";
pub const CUSTOM_URL: &str = "browserCustomSearchUrl";
pub const AUTO_SHOW: &str = "browserAutoShowFloatingPreview";
/// talia's own: new tabs run in this computer's web engine.
pub const ON_THIS_COMPUTER: &str = "browserOnThisComputer";
/// What was chosen before that was on by default is settled ([`crate::store::Store::settle_browser`]).
/// It stands in no file under this name, but is there as long as the file of that is.
pub const SETTLED: &str = "browserOnThisComputerSettled";
/// Why they do not, as the person was told last.
pub const TOLD_WHY_NOT: &str = "browserOnThisComputerTold";

/// Set when this app's own recordings draw the pressed keys and buttons: until then their rows
/// would change nothing, and are not shown.
pub const PRESSES_RECORDED: bool = false;
/// The same for the page that floats over the chat by itself.
pub const PREVIEW_FLOATS: bool = true;

/// Whether the row of this setting does something here.
#[must_use]
pub fn offered(id: &str) -> bool {
    match id {
        "browser-recording-key-presses" | "browser-recording-mouse-presses" => PRESSES_RECORDED,
        "browser-auto-show-floating-preview" => PREVIEW_FLOATS,
        "browser-on-this-computer" => cfg!(any(target_os = "linux", target_os = "macos")),
        _ => true,
    }
}

/// The size a new tab's page is given.
#[must_use]
pub fn viewport(device: &Device) -> Viewport {
    Viewport::read(&device.value(VIEWPORT))
}

/// The zoom of a new tab's page.
#[must_use]
pub fn zoom(device: &Device) -> f64 {
    let kept = device.value(ZOOM).as_f64();
    kept.filter(|one| browser_extras::ZOOM_LEVELS.contains(one))
        .unwrap_or(1.0)
}

/// The colours a new tab's page is asked to use.
#[must_use]
pub fn scheme(device: &Device) -> Scheme {
    match device.value(APPEARANCE).as_str() {
        Some("light") => Scheme::Light,
        Some("dark") => Scheme::Dark,
        _ => Scheme::System,
    }
}

/// What a recording of a tab is made with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Recording {
    pub frame_rate: u32,
    pub key_presses: bool,
    pub mouse_presses: bool,
}

#[must_use]
pub fn recording(device: &Device) -> Recording {
    Recording {
        frame_rate: if device.value(FRAME_RATE) == 60 {
            60
        } else {
            30
        },
        key_presses: device.value(KEY_PRESSES) == true,
        mouse_presses: device.value(MOUSE_PRESSES) == true,
    }
}

/// Whether a page an agent opens floats over the chat by itself.
#[must_use]
pub fn floats_by_itself(device: &Device) -> bool {
    device.value(AUTO_SHOW) != false
}

/// Whether new tabs run in this computer's web engine, where it has one.
#[must_use]
pub fn on_this_computer(device: &Device) -> bool {
    device.value(ON_THIS_COMPUTER) == true
}

/// Whether they do so for somebody who has not chosen. Before macOS 14 the system keeps no sign-ins
/// for a profile, so there it is only for those who ask for it.
#[must_use]
pub fn starts_on() -> bool {
    static IS_ON: OnceLock<bool> = OnceLock::new();
    *IS_ON.get_or_init(|| {
        if cfg!(target_os = "macos") {
            let version = "/System/Library/CoreServices/SystemVersion.plist";
            std::fs::read_to_string(version).is_ok_and(|text| mac_of(&text) >= Some(14))
        } else {
            cfg!(target_os = "linux")
        }
    })
}

/// The first number of macOS's version, by the system's own list.
fn mac_of(list: &str) -> Option<u32> {
    let (_, version) = list.split_once("<key>ProductVersion</key>")?;
    let (_, version) = version.split_once("<string>")?;
    let (version, _) = version.split_once("</string>")?;
    version.trim().split('.').next()?.parse().ok()
}

/// Gives a new tab (`preview.open`) what is chosen for new tabs.
pub fn open_with(call: &mut Call, device: &Device) {
    call.payload["profileId"] = profiles::default_id(device).into();
    call.payload["viewport"] = viewport(device).value();
    call.payload["zoomFactor"] = zoom(device).into();
    call.payload["colorScheme"] = match scheme(device) {
        Scheme::System => "system",
        Scheme::Light => "light",
        Scheme::Dark => "dark",
    }
    .into();
}

/// Tells the server this device's profiles, which agents can name, and the frame rate that their
/// recordings are made with (`BrowserProfileReporter.ts`).
#[must_use]
pub fn report(device: &Device) -> Call {
    Call::change(
        "preview.reportProfiles",
        json!({
            "profiles": match device.value(profiles::PROFILES) {
                Value::Array(made) => made,
                _ => Vec::new(),
            },
            "defaultProfileId": profiles::default_id(device),
            "recordingFrameRate": recording(device).frame_rate,
        }),
    )
}

/// The size in the words of the list: `fill`, `responsive` or a device's id.
#[must_use]
pub fn choice_of(viewport: &Viewport) -> &str {
    match viewport {
        Viewport::Fill => "fill",
        Viewport::Preset(id, ..) if PRESETS.iter().any(|one| one.0 == id) => id,
        Viewport::Preset(..) | Viewport::Freeform(..) => "responsive",
    }
}

/// What a choice of the list keeps, coming from `now`.
#[must_use]
pub fn chosen(now: &Viewport, choice: &str) -> Option<Value> {
    let next = match choice {
        "fill" => Viewport::Fill,
        "responsive" => {
            let (width, height) = now.size().unwrap_or((1280, 800));
            Viewport::Freeform(width, height)
        }
        id => Viewport::of_preset(id)?,
    };
    Some(next.value())
}

/// What a typed width or height keeps; none when it is no size the server takes, or the same.
#[must_use]
pub fn sized(now: &Viewport, typed: &str, of_width: bool) -> Option<Value> {
    let typed: u32 = typed.trim().parse().ok()?;
    let (width, height) = now.size().unwrap_or((1280, 800));
    let (width, height) = if of_width {
        (typed, height)
    } else {
        (width, typed)
    };
    (browser_extras::takes(width, height) && now.size() != Some((width, height)))
        .then(|| Viewport::Freeform(width, height).value())
}

/// The size on its side.
#[must_use]
pub fn turned(now: &Viewport) -> Value {
    now.turned().value()
}

const DUCKDUCKGO: &str = "https://duckduckgo.com/?q=%s";

/// `encodeURIComponent`.
fn component(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn filled(template: &str, query: &str) -> String {
    template.replace("%s", &component(query))
}

/// `isValidSearchUrlTemplate`: an http(s) address with `%s` after its host.
#[must_use]
pub fn takes_search(template: &str) -> bool {
    if !template.contains("%s") {
        return false;
    }
    let (Ok(one), Ok(other)) = (
        Url::parse(&filled(template, "a")),
        Url::parse(&filled(template, "b")),
    ) else {
        return false;
    };
    let authority = |url: &Url| {
        format!(
            "{}:{}@{}:{:?}",
            url.username(),
            url.password().unwrap_or_default(),
            url.host_str().unwrap_or_default(),
            url.port()
        )
    };
    matches!(one.scheme(), "http" | "https") && authority(&one) == authority(&other)
}

/// `resolveSearchUrlTemplate`.
#[must_use]
pub fn search_template(device: &Device) -> String {
    let engine = device.value(ENGINE);
    match engine.as_str() {
        Some("google") => "https://www.google.com/search?q=%s".to_owned(),
        Some("bing") => "https://www.bing.com/search?q=%s".to_owned(),
        Some("brave") => "https://search.brave.com/search?q=%s".to_owned(),
        Some("kagi") => "https://kagi.com/search?q=%s".to_owned(),
        Some("ecosia") => "https://www.ecosia.org/search?q=%s".to_owned(),
        Some("custom") => {
            let custom = device.value(CUSTOM_URL);
            let custom = custom.as_str().unwrap_or_default().trim();
            if takes_search(custom) {
                custom.to_owned()
            } else {
                DUCKDUCKGO.to_owned()
            }
        }
        _ => DUCKDUCKGO.to_owned(),
    }
}

const NOT_WEB: [&str; 14] = [
    "about:",
    "blob:",
    "chrome:",
    "data:",
    "file:",
    "ftp:",
    "javascript:",
    "mailto:",
    "sms:",
    "ssh:",
    "tel:",
    "view-source:",
    "ws:",
    "wss:",
];

/// `previewUrlProtocol`: `name:` in front, in small letters.
fn protocol(address: &str) -> Option<String> {
    let (name, _) = address.split_once(':')?;
    let mut letters = name.chars();
    (letters.next()?.is_ascii_alphabetic()
        && letters.all(|one| one.is_ascii_alphanumeric() || "+.-".contains(one)))
    .then(|| format!("{}:", name.to_ascii_lowercase()))
}

/// `scheme://`, or `http:/` and `https:/`.
fn with_authority(address: &str) -> bool {
    protocol(address).is_some_and(|name| {
        let rest = &address[name.len()..];
        rest.starts_with("//")
            || matches!(name.as_str(), "http:" | "https:") && rest.starts_with('/')
    })
}

fn digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

/// `host:1234`, then nothing or a path.
fn bare_port(address: &str) -> bool {
    let authority = address.split(['/', '?', '#']).next().unwrap_or_default();
    authority
        .split_once(':')
        .is_some_and(|(host, port)| !host.is_empty() && !host.contains('@') && digits(port))
}

/// `localhost`, or a name under it.
fn local_name(host: &str) -> bool {
    let host = host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase();
    let label = |one: &str| {
        !one.is_empty()
            && !one.starts_with('-')
            && !one.ends_with('-')
            && one.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    };
    let mut labels = host.rsplit('.');
    labels.next() == Some("localhost") && labels.all(label)
}

/// A local name, an IPv4 address or an IPv6 address in brackets.
fn address_host(host: &str) -> bool {
    let ipv4 =
        host.split('.').count() == 4 && host.split('.').all(|one| digits(one) && one.len() <= 3);
    let ipv6 = host
        .strip_prefix('[')
        .and_then(|one| one.strip_suffix(']'))
        .is_some_and(|one| {
            !one.is_empty()
                && one
                    .chars()
                    .all(|c| c.is_ascii_hexdigit() || ":.".contains(c))
        });
    local_name(host) || ipv4 || ipv6
}

/// Two or more names with dots between.
fn dotted(host: &str) -> bool {
    let host = host.strip_suffix('.').unwrap_or(host);
    host.contains('.') && host.split('.').all(|one| !one.is_empty())
}

/// Whether `normalizePreviewUrl` makes an address of it.
fn parses(typed: &str) -> bool {
    let protocol = protocol(typed);
    if protocol
        .as_deref()
        .is_some_and(|one| NOT_WEB.contains(&one))
    {
        return false;
    }
    let explicit = with_authority(typed)
        || matches!(protocol.as_deref(), Some("http:" | "https:")) && !bare_port(typed);
    let candidate = if explicit {
        typed.to_owned()
    } else {
        format!("https://{typed}")
    };
    Url::parse(&candidate).is_ok_and(|url| matches!(url.scheme(), "http" | "https"))
}

/// `normalizePreviewUrl`, up to the parsing of it: with the scheme that goes without saying.
pub(crate) fn normalized(typed: &str) -> Option<String> {
    let typed = typed.trim();
    if !parses(typed) {
        return None;
    }
    let explicit = with_authority(typed)
        || matches!(protocol(typed).as_deref(), Some("http:" | "https:")) && !bare_port(typed);
    if explicit {
        return Some(typed.to_owned());
    }
    let small = typed.to_ascii_lowercase();
    let here = ["localhost", "127.0.0.1", "0.0.0.0", "[::]", "[::1]"];
    let here = here.iter().any(|name| {
        let after = small.strip_prefix(name);
        after.is_some_and(|rest| rest.is_empty() || rest.starts_with([':', '/']))
    });
    let scheme = if here { "http" } else { "https" };
    Some(format!("{scheme}://{typed}"))
}

/// An address that is of this machine, however it is written.
fn loopback(address: &str) -> bool {
    let Ok(url) = Url::parse(&format!("https://{address}")) else {
        return false;
    };
    match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback() || ip.is_unspecified(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback() || ip.is_unspecified(),
        Some(url::Host::Domain(name)) => local_name(name),
        None => false,
    }
}

/// `user@domain` and nothing else, the domain's last name starting with a letter.
fn email(address: &str) -> bool {
    let plain = |one: &str| {
        !one.is_empty() && !one.contains(|c: char| c.is_whitespace() || "@:/?#\\".contains(c))
    };
    let Some((user, domain)) = address.split_once('@') else {
        return false;
    };
    let domain = domain.strip_suffix('.').unwrap_or(domain);
    let names: Vec<&str> = domain.split('.').collect();
    plain(user)
        && names.len() > 1
        && names.iter().all(|one| plain(one))
        && names
            .last()
            .and_then(|one| one.chars().next())
            .is_some_and(char::is_alphabetic)
}

/// What the address bar opens for what was typed (`resolveAddressBarInput`): the address, which
/// the server completes, or a search with `template`. `None` for what no tab opens.
#[must_use]
pub fn address_for(typed: &str, template: &str) -> Option<String> {
    let typed = typed.trim();
    let address = Some(typed.to_owned());
    let search = || Some(filled(template, typed));
    if typed.is_empty() {
        return None;
    }
    if with_authority(typed) {
        return parses(typed).then(|| typed.to_owned());
    }
    let relative = typed
        .strip_prefix("//")
        .filter(|rest| rest.starts_with(|c: char| !c.is_whitespace() && !"/?#\\".contains(c)));
    let rest = relative.unwrap_or(typed);
    if rest.contains(char::is_whitespace) {
        // Words are a search, unless they start with a local host and a path.
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        if authority.len() < rest.len() {
            let (host, port) = match authority.rsplit_once(':') {
                Some((host, port)) if digits(port) => (host, true),
                _ => (authority, false),
            };
            let fits = if port {
                address_host(host)
            } else {
                local_name(host)
            };
            if fits && !host.contains(char::is_whitespace) && parses(typed) {
                return address;
            }
        }
        return search();
    }
    if let Some(name) = protocol(typed)
        && (NOT_WEB.contains(&name.as_str()) || !bare_port(typed))
    {
        if name == "http:" || name == "https:" {
            return parses(typed).then(|| typed.to_owned());
        }
        return if NOT_WEB.contains(&name.as_str()) {
            None
        } else {
            search()
        };
    }
    if relative.is_none() && email(rest) && !loopback(rest) {
        return search();
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let whole = authority
        .split_once('@')
        .map_or(authority, |(_, host)| host);
    let host = match whole.rsplit_once(':') {
        Some((host, port)) if digits(port) => host,
        _ => whole,
    };
    if (host.len() < whole.len() || address_host(host) || dotted(host)) && parses(typed) {
        return address;
    }
    search()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_number_of_macos_is_read() {
        let list = |version: &str| {
            format!(
                "<dict>\n\t<key>ProductBuildVersion</key>\n\t<string>22G1</string>\n\t\
                <key>ProductVersion</key>\n\t<string>{version}</string>\n</dict>"
            )
        };
        assert_eq!(mac_of(&list("13.7.8")), Some(13));
        assert_eq!(mac_of(&list("26.1")), Some(26));
        assert_eq!(mac_of(&list("14")), Some(14));
        assert_eq!(mac_of("<dict></dict>"), None);
    }

    #[test]
    fn the_address_bar_is_the_web_apps() {
        let web: Value = serde_json::from_str(include_str!(
            "../tests/upstream/expected/browser_settings.json"
        ))
        .unwrap();
        let text = |value: &Value| value.as_str().map(str::to_owned);
        for case in web["templates"].as_array().unwrap() {
            let mut device = Device::default();
            device.set(ENGINE, case["engine"].clone());
            device.set(CUSTOM_URL, case["url"].clone());
            assert_eq!(
                Some(search_template(&device)),
                text(&case["template"]),
                "{case}"
            );
            let url = case["url"].as_str().unwrap();
            assert_eq!(takes_search(url.trim()), case["valid"] == true, "{case}");
        }
        let template = web["template"].as_str().unwrap();
        for case in web["addresses"].as_array().unwrap() {
            let input = case["input"].as_str().unwrap();
            assert_eq!(
                address_for(input, template),
                text(&case["opens"]),
                "{input:?}"
            );
        }
    }

    #[test]
    fn a_new_tab_is_given_what_is_chosen() {
        let mut device = Device::default();
        let mut call = crate::browser::open("t", None);
        open_with(&mut call, &device);
        assert_eq!(call.payload["viewport"], json!({"_tag": "fill"}));
        assert_eq!(call.payload["colorScheme"], "system");
        assert_eq!(call.payload["zoomFactor"], json!(1.0));
        device.set(VIEWPORT, chosen(&Viewport::Fill, "iphone-se").unwrap());
        device.set(ZOOM, json!(0.33));
        device.set(APPEARANCE, "dark".into());
        open_with(&mut call, &device);
        assert_eq!(call.payload["viewport"]["presetId"], "iphone-se");
        assert_eq!(call.payload["zoomFactor"], json!(0.33));
        assert_eq!(call.payload["colorScheme"], "dark");
    }

    #[test]
    fn a_size_is_typed_turned_and_refused() {
        let now = Viewport::Freeform(1280, 800);
        assert_eq!(chosen(&Viewport::Fill, "responsive"), Some(now.value()));
        assert_eq!(choice_of(&now), "responsive");
        assert_eq!(
            sized(&now, " 400 ", true),
            Some(Viewport::Freeform(400, 800).value())
        );
        assert_eq!(sized(&now, "800", false), None);
        assert_eq!(sized(&now, "239", true), None);
        // More area than a page can have.
        let wide = Viewport::Freeform(3000, 800);
        assert_eq!(sized(&wide, "3000", false), None);
        assert_eq!(sized(&now, "1.5", true), None);
        assert_eq!(turned(&now), Viewport::Freeform(800, 1280).value());
        assert_eq!(chosen(&now, "no-such"), None);
    }
}
