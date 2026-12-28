//! `Sources.ts`: the browsers, where each keeps its profiles, and which profiles those are.

use std::path::{Path, PathBuf};

use serde_json::Value;
use talia_prims::js;

use super::{
    Computer, Jar, Platform, Reason, Source, SourceProfile, chromium, database, firefox, running,
    safari,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SourceId {
    Chrome,
    Chromium,
    Edge,
    Brave,
    Vivaldi,
    Opera,
    Arc,
    Helium,
    Safari,
    Firefox,
    Zen,
}

impl SourceId {
    /// In upstream's order.
    pub const ALL: [Self; 11] = [
        Self::Chrome,
        Self::Chromium,
        Self::Edge,
        Self::Brave,
        Self::Vivaldi,
        Self::Opera,
        Self::Arc,
        Self::Helium,
        Self::Safari,
        Self::Firefox,
        Self::Zen,
    ];

    /// Upstream's word for it.
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Chrome => "chrome",
            Self::Chromium => "chromium",
            Self::Edge => "edge",
            Self::Brave => "brave",
            Self::Vivaldi => "vivaldi",
            Self::Opera => "opera",
            Self::Arc => "arc",
            Self::Helium => "helium",
            Self::Safari => "safari",
            Self::Firefox => "firefox",
            Self::Zen => "zen",
        }
    }

    /// What it is called.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Chrome => "Chrome",
            Self::Chromium => "Chromium",
            Self::Edge => "Microsoft Edge",
            Self::Brave => "Brave",
            Self::Vivaldi => "Vivaldi",
            Self::Opera => "Opera",
            Self::Arc => "Arc",
            Self::Helium => "Helium",
            Self::Safari => "Safari",
            Self::Firefox => "Firefox",
            Self::Zen => "Zen",
        }
    }

    fn kind(self) -> Kind {
        let chromium = |service, account, keyring| Kind::Chromium {
            keychain: (service, account),
            keyring,
        };
        match self {
            Self::Chrome => chromium("Chrome Safe Storage", "Chrome", Some("chrome")),
            Self::Chromium => chromium("Chromium Safe Storage", "Chromium", Some("chromium")),
            Self::Edge => chromium(
                "Microsoft Edge Safe Storage",
                "Microsoft Edge",
                Some("msedge"),
            ),
            Self::Brave => chromium("Brave Safe Storage", "Brave", Some("brave")),
            // Its password is there under Chrome's name.
            Self::Vivaldi => chromium("Vivaldi Safe Storage", "Vivaldi", Some("chrome")),
            Self::Opera => chromium("Opera Safe Storage", "Opera", Some("opera")),
            Self::Arc => chromium("Arc Safe Storage", "Arc", None),
            // And this one's under Chromium's.
            Self::Helium => chromium("Helium Storage Key", "Helium", Some("chromium")),
            Self::Safari => Kind::Safari,
            Self::Firefox | Self::Zen => Kind::Firefox,
        }
    }

    /// The folders it can have its profiles in. The first is the usual one; none where it is not made
    /// for this system.
    fn roots(self, computer: &Computer) -> Vec<PathBuf> {
        let support = |path: &str| {
            let support = computer.home.join("Library/Application Support");
            vec![support.join(path)]
        };
        let config = |path: &str| vec![computer.config_home.join(path)];
        let chrome = |path: &str| vec![computer.chrome_config_home.join(path)];
        let home = |path: &str| computer.home.join(path);
        // A home that is not known is no place to look from.
        if !computer.home.is_absolute() {
            return Vec::new();
        }
        match (computer.platform, self) {
            (Platform::Mac, Self::Chrome) => support("Google/Chrome"),
            (Platform::Mac, Self::Chromium) => support("Chromium"),
            (Platform::Mac, Self::Edge) => support("Microsoft Edge"),
            (Platform::Mac, Self::Brave) => support("BraveSoftware/Brave-Browser"),
            (Platform::Mac, Self::Vivaldi) => support("Vivaldi"),
            (Platform::Mac, Self::Opera) => support("com.operasoftware.Opera"),
            (Platform::Mac, Self::Arc) => support("Arc/User Data"),
            (Platform::Mac, Self::Helium) => support("net.imput.helium"),
            (Platform::Mac, Self::Safari) => {
                vec![home(
                    "Library/Containers/com.apple.Safari/Data/Library/Cookies",
                )]
            }
            (Platform::Mac, Self::Firefox) => support("Firefox"),
            (Platform::Mac, Self::Zen) => support("zen"),
            (Platform::Linux, Self::Chrome) => chrome("google-chrome"),
            (Platform::Linux, Self::Chromium) => chrome("chromium"),
            (Platform::Linux, Self::Edge) => config("microsoft-edge"),
            (Platform::Linux, Self::Brave) => config("BraveSoftware/Brave-Browser"),
            (Platform::Linux, Self::Vivaldi) => config("vivaldi"),
            (Platform::Linux, Self::Opera) => config("opera"),
            (Platform::Linux, Self::Helium) => config("net.imput.helium"),
            (Platform::Linux, Self::Arc | Self::Safari) => Vec::new(),
            (Platform::Linux, Self::Firefox) => vec![
                home(".mozilla/firefox"),
                home("snap/firefox/common/.mozilla/firefox"),
            ],
            (Platform::Linux, Self::Zen) => vec![
                computer.config_home.join("zen"),
                home(".zen"),
                home(".var/app/app.zen_browser.zen/zen"),
            ],
        }
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Chromium {
        /// The service and the account of its password on a Mac.
        keychain: (&'static str, &'static str),
        /// The `application` of its password on Linux.
        keyring: Option<&'static str>,
    },
    Firefox,
    Safari,
}

/// One browser on this computer, with the profiles a listing just found.
struct Installed {
    id: SourceId,
    root: PathBuf,
    profiles: Vec<SourceProfile>,
}

/// `listSources`.
pub(super) fn list(computer: &Computer) -> Vec<Source> {
    let source = |id| one(computer, id);
    SourceId::ALL.into_iter().map(source).collect()
}

pub(super) fn one(computer: &Computer, id: SourceId) -> Source {
    Source {
        id,
        profiles: available(id, computer).map(|installed| installed.profiles),
    }
}

/// The reading half of `importCookies`: it is looked again whether the browser is there and closed, and
/// the folder has to be one of a listing made now.
pub(super) fn read(computer: &Computer, id: SourceId, directory: &str) -> Result<Jar, Reason> {
    let installed = available(id, computer)?;
    let known = { installed.profiles.iter() }.find(|profile| profile.directory == directory);
    let profile = known.ok_or(Reason::UnknownSourceProfile)?;
    let file = installed.database(profile).ok_or(Reason::ReadFailed)?;
    let whole = |cookies| Jar {
        cookies,
        ..Jar::default()
    };
    match id.kind() {
        Kind::Chromium { keychain, keyring } => {
            let secrets = &*computer.secrets;
            let keys = chromium::keys(computer.platform, secrets, keychain, keyring)?;
            chromium::read(&file, &keys)
        }
        Kind::Firefox => Ok(whole(firefox::read(&file)?)),
        Kind::Safari => safari::read(&file).map(whole),
    }
}

/// `unavailableReason`, or the browser.
fn available(id: SourceId, computer: &Computer) -> Result<Installed, Reason> {
    let mut roots = id.roots(computer);
    if roots.is_empty() {
        return Err(Reason::UnsupportedPlatform);
    }
    let others = roots.split_off(1);
    let root = roots.remove(0);
    let mut profiles: Vec<SourceProfile> = Vec::new();
    for profile in profiles_in(id, computer.platform, &root) {
        // Two entries of a Firefox can name one folder, which upstream looks at on Linux alone.
        let whole = resolved(&root, &profile.directory);
        if computer.platform == Platform::Mac
            || !profiles
                .iter()
                .any(|one| resolved(&root, &one.directory) == whole)
        {
            profiles.push(profile);
        }
    }
    // Those of a second installation have their whole path, so that they are read from there.
    for other in others {
        for mut profile in profiles_in(id, computer.platform, &other) {
            let whole = resolved(&other, &profile.directory);
            if !profiles
                .iter()
                .any(|one| resolved(&root, &one.directory) == whole)
            {
                profile.directory = whole.to_string_lossy().into_owned();
                profiles.push(profile);
            }
        }
    }
    let installed = Installed { id, root, profiles };
    // An installer makes empty folders.
    let mut databases = { installed.profiles.iter() }.map(|profile| installed.database(profile));
    if !databases.any(|file| file.is_some()) {
        return Err(Reason::NotInstalled);
    }
    if installed.is_running(computer) {
        return Err(Reason::BrowserRunning);
    }
    if matches!(id.kind(), Kind::Safari)
        && database_in(id, &installed.root).is_some_and(|jar| safari::is_denied(&jar))
    {
        return Err(Reason::NeedsFullDiskAccess);
    }
    Ok(installed)
}

impl Installed {
    fn folder(&self, profile: &SourceProfile) -> PathBuf {
        resolved(&self.root, &profile.directory)
    }

    fn database(&self, profile: &SourceProfile) -> Option<PathBuf> {
        database_in(self.id, &self.folder(profile))
    }

    /// `isSourceRunning`.
    fn is_running(&self, computer: &Computer) -> bool {
        match self.id.kind() {
            Kind::Chromium { .. } => running::chromium(&self.root, computer),
            Kind::Firefox => {
                let mut folders = self.profiles.iter().map(|profile| self.folder(profile));
                folders.any(|folder| running::firefox(&folder, computer))
            }
            // It puts a whole new file in the place of the old one.
            Kind::Safari => false,
        }
    }
}

/// `resolveCookieDatabase`: a Chromium since 96 has it under `Network` and leaves the old one behind.
fn database_in(id: SourceId, profile: &Path) -> Option<PathBuf> {
    let names: &[&str] = match id.kind() {
        Kind::Chromium { .. } => &["Network/Cookies", "Cookies"],
        Kind::Firefox => &["cookies.sqlite"],
        Kind::Safari => &["Cookies.binarycookies"],
    };
    let files = names.iter().map(|name| profile.join(name));
    { files }.find(|file| is_file(file))
}

fn is_file(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|about| about.is_file())
}

/// `path.normalize`, with a slash at the end taken away or kept as it was.
fn normal(path: &str) -> String {
    let is_absolute = path.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." if parts.last().is_some_and(|last| *last != "..") => {
                parts.pop();
            }
            ".." if is_absolute => {}
            part => parts.push(part),
        }
    }
    let end = if path.ends_with('/') { "/" } else { "" };
    match (is_absolute, parts.is_empty()) {
        (true, true) => "/".to_owned(),
        (true, false) => format!("/{}{end}", parts.join("/")),
        (false, true) => format!(".{end}"),
        (false, false) => format!("{}{end}", parts.join("/")),
    }
}

/// `path.resolve`: a whole path stands for itself.
fn resolved(root: &Path, directory: &str) -> PathBuf {
    let path = root.join(directory);
    let path = normal(&path.to_string_lossy());
    let bare = path.strip_suffix('/').filter(|bare| !bare.is_empty());
    PathBuf::from(bare.unwrap_or(&path))
}

/// The folders in one, and what can lead to a folder, in the order of their names.
fn folders(folder: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let mut names: Vec<String> = entries
        .filter(|entry| {
            let kind = entry.file_type();
            kind.is_ok_and(|kind| kind.is_dir() || kind.is_symlink())
        })
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    names.sort_unstable();
    names
}

/// `readFileString`.
fn text(file: &Path) -> Option<String> {
    let bytes = std::fs::read(file).ok()?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    Some(
        text.strip_prefix('\u{feff}')
            .map_or(text.clone(), str::to_owned),
    )
}

/// `listSourceProfilesInDirectory`.
fn profiles_in(id: SourceId, platform: Platform, root: &Path) -> Vec<SourceProfile> {
    let has_database =
        |profile: &SourceProfile| database_in(id, &resolved(root, &profile.directory)).is_some();
    let named = |directory: String, name: String| SourceProfile {
        directory,
        name,
        cookies: None,
    };
    let mut profiles = match id.kind() {
        Kind::Safari => return safari_profiles(root),
        Kind::Firefox => {
            let declared = text(&root.join("profiles.ini"));
            let mut profiles = declared.map_or_else(Vec::new, |ini| declared_firefox(&ini, root));
            profiles.retain(has_database);
            if profiles.is_empty() {
                let prefix = match platform {
                    Platform::Mac => "Profiles/",
                    Platform::Linux => "",
                };
                profiles = { folders(&root.join(prefix)).into_iter() }
                    .map(|name| named(format!("{prefix}{name}"), name))
                    .filter(has_database)
                    .collect();
            }
            profiles
        }
        Kind::Chromium { .. } => {
            let declared = text(&root.join("Local State"));
            let declared = declared.and_then(|state| declared_chromium(&state));
            match declared.filter(|declared| !declared.is_empty()) {
                Some(declared) => declared,
                None => { folders(root).into_iter() }
                    .filter(|name| is_plain(name))
                    .map(|name| named(name.clone(), name))
                    .filter(has_database)
                    .collect(),
            }
        }
    };
    for profile in &mut profiles {
        let database = database_in(id, &resolved(root, &profile.directory));
        profile.cookies = database.and_then(|file| count(id, &file));
    }
    profiles
}

/// `countProfileCookies`; none when it cannot be counted.
fn count(id: SourceId, file: &Path) -> Option<i64> {
    let database = database::open(file).ok()?;
    let query = if matches!(id.kind(), Kind::Firefox) {
        "select count(*) from moz_cookies where originAttributes = ''"
    } else if database::has_table(&database, "cookies").ok()? {
        "select count(*) from cookies"
    } else {
        return Some(0);
    };
    database.query_row(query, [], |row| row.get(0)).ok()
}

/// A text that is empty without the spaces around it says nothing.
fn said(text: Option<&str>) -> Option<String> {
    text.map(js::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

/// `isSafeProfileDirectory`: the browser's own file, but anybody who writes as this user can change it.
fn is_plain(directory: &str) -> bool {
    !matches!(directory, "" | "." | "..") && !directory.contains(['/', '\\', '\0'])
}

/// The names in `Local State`; none when it is not as it should be.
fn declared_chromium(state: &str) -> Option<Vec<SourceProfile>> {
    let state: Value = serde_json::from_str(state).ok()?;
    let Some(profile) = state.as_object()?.get("profile") else {
        return Some(Vec::new());
    };
    let Some(cache) = profile.as_object()?.get("info_cache") else {
        return Some(Vec::new());
    };
    let mut profiles = Vec::new();
    for (directory, about) in cache.as_object()? {
        let name = match about.as_object()?.get("name") {
            Some(name) => Some(name.as_str()?),
            None => None,
        };
        if is_plain(directory) {
            profiles.push(SourceProfile {
                directory: directory.clone(),
                name: said(name).unwrap_or_else(|| directory.clone()),
                cookies: None,
            });
        }
    }
    Some(profiles)
}

/// `parseFirefoxProfiles`: the parts `[Profile0]` and on; `[Install…]` say which one is started.
fn declared_firefox(ini: &str, root: &Path) -> Vec<SourceProfile> {
    #[derive(Default)]
    struct Block {
        name: Option<String>,
        path: Option<String>,
        is_relative: Option<String>,
    }
    let is_profile = |line: &str| {
        let line = line.to_ascii_lowercase();
        let number = line
            .strip_prefix("[profile")
            .and_then(|rest| rest.strip_suffix(']'));
        number.is_some_and(|number| {
            !number.is_empty() && number.bytes().all(|digit| digit.is_ascii_digit())
        })
    };
    let profile = |block: Block| {
        let path = block
            .path
            .filter(|path| !path.is_empty() && !path.contains('\0'))?;
        let is_absolute = path.starts_with('/');
        let is_good = match block.is_relative.as_deref() {
            // Out of the browser's folder only where the file says so openly.
            None | Some("1") => {
                !is_absolute && resolved(root, &path).starts_with(resolved(root, ""))
            }
            Some("0") => is_absolute,
            Some(_) => false,
        };
        let directory = is_good.then(|| normal(&path))?;
        Some(SourceProfile {
            name: said(block.name.as_deref()).unwrap_or_else(|| directory.clone()),
            directory,
            cookies: None,
        })
    };
    let mut blocks = Vec::new();
    let mut current: Option<Block> = None;
    for line in ini.split('\n').map(js::trim) {
        if line.starts_with('[') {
            blocks.extend(current.take());
            current = is_profile(line).then(Block::default);
            continue;
        }
        let (Some(block), Some((key, value))) = (current.as_mut(), line.split_once('=')) else {
            continue;
        };
        let value = Some(js::trim(value).to_owned());
        match js::trim(key).to_ascii_lowercase().as_str() {
            "name" => block.name = value,
            "path" => block.path = value,
            "isrelative" => block.is_relative = value,
            _ => {}
        }
    }
    blocks.extend(current);
    blocks.into_iter().filter_map(profile).collect()
}

/// `isSafariProfileUuid`.
fn is_uuid(text: &str) -> bool {
    let parts: Vec<&str> = text.split('-').collect();
    parts.iter().map(|part| part.len()).eq([8, 4, 4, 4, 12]) && { parts.iter() }
        .all(|part| part.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

struct SafariProfile {
    title: Option<String>,
    id: String,
}

/// `listSafariProfiles`: the first one's cookies are in the root, the others' each in a store of their
/// own.
fn safari_profiles(root: &Path) -> Vec<SourceProfile> {
    let library = root.parent().unwrap_or(root);
    let declared = safari_declared(&library.join("Safari/SafariTabs.db")).unwrap_or_default();
    let named = |directory: String, name: String| SourceProfile {
        directory,
        name,
        cookies: None,
    };
    let first = declared.iter().find(|one| one.id == "DefaultProfile");
    let first = first.map_or_else(
        || "Safari".to_owned(),
        |one| said(one.title.as_deref()).unwrap_or_else(|| "Personal".to_owned()),
    );
    let mut profiles = vec![named(".".to_owned(), first)];
    let stores = library.join("WebKit/WebsiteDataStore");
    let store = |id: &str| {
        stores
            .join(id)
            .join("Cookies")
            .to_string_lossy()
            .into_owned()
    };
    for one in declared.iter().filter(|one| is_uuid(&one.id)) {
        let name = said(one.title.as_deref()).unwrap_or_else(|| one.id.clone());
        profiles.push(named(store(&one.id.to_ascii_lowercase()), name));
    }
    // Where the names can be read, a store without one is of a profile that was deleted.
    if declared.is_empty() {
        for id in folders(&stores).into_iter().filter(|id| is_uuid(id)) {
            let directory = store(&id);
            if is_file(&Path::new(&directory).join("Cookies.binarycookies")) {
                profiles.push(named(directory, id));
            }
        }
    }
    profiles
}

fn safari_declared(file: &Path) -> Result<Vec<SafariProfile>, database::Failed> {
    let database = database::open(file)?;
    let query = "select title, external_uuid from bookmarks \
                 where parent = 0 and type = 1 and subtype = 2 and deleted = 0 \
                 order by order_index";
    database::rows(&database, query, |row| {
        Ok(SafariProfile {
            title: database::text_or_null(row, "title")?,
            id: database::text(row, "external_uuid")?,
        })
    })
}
