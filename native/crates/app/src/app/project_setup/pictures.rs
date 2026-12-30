//! The pictures of projects that have no chosen icon: the server finds one in the project's
//! folder, or says there is none (`ProjectFavicon`'s automatic icon). The file stays on this
//! device, so that it is there at the next start, and is asked for again after half an hour, on a
//! new connection and when a clone moves on; the same version is not got again
//! (`projectFaviconCache`, `projectFaviconUrls`).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use rune::Pixels;
use rune_text_fonts::fonts::default_fonts::native_inter_bytes;
use serde_json::json;
use skrifa::{FontRef, MetadataProvider as _};
use talia_native_client::attached::{self, Decoded, Source};
use talia_native_client::connection::State as Connection;
use talia_native_client::favicons::{self, Entry, Version};
use talia_native_client::project_setup::icon::Chosen;
use talia_native_client::time::Millis;
use talia_native_client::{Call, NOT_REACHED, Refusal, wire};

use super::super::{Main, pull_sharing};
use crate::app::conversation::decode;
use crate::app::favicons::Icons;

/// A side of a picture in pixels: it is shown at sixteen points, on screens of up to four.
const SIDE: u32 = 64;

/// What is known of the picture of one folder.
pub(super) enum Picture {
    Asked,
    Shown(Icon),
    Missing,
}

/// The picture of a project. One that was kept is made into pixels when it is first drawn: a start
/// has those of all projects at once, and shows few of them.
#[derive(Clone, Debug)]
pub(crate) struct Icon(Arc<Drawn>);

#[derive(Debug)]
struct Drawn {
    kept: Option<Arc<Entry>>,
    pixels: OnceLock<Option<Pixels>>,
}

impl Icon {
    fn new(pixels: Pixels) -> Self {
        let pixels = OnceLock::from(Some(pixels));
        Self(Arc::new(Drawn { kept: None, pixels }))
    }

    fn kept(entry: Arc<Entry>) -> Self {
        let (kept, pixels) = (Some(entry), OnceLock::new());
        Self(Arc::new(Drawn { kept, pixels }))
    }

    /// None where the kept file cannot be read.
    pub(crate) fn pixels(&self) -> Option<&Pixels> {
        let made = self.0.pixels.get_or_init(|| {
            let file = self.0.kept.as_ref()?.bytes()?;
            picture(&file).as_ref().map(pixels)
        });
        made.as_ref()
    }

    /// It was to be drawn and could not be.
    fn is_broken(&self) -> bool {
        matches!(self.0.pixels.get(), Some(None))
    }

    /// Whether it is known, without making pixels for that, that both are drawn the same.
    pub(crate) fn is_as(&self, other: &Self) -> bool {
        let made = |one: &Self| Some(one.0.pixels.get()?.as_ref()?.signature());
        Arc::ptr_eq(&self.0, &other.0) || made(self).is_some_and(|one| made(other) == Some(one))
    }
}

/// Why there is no picture after it was asked for.
enum Without {
    /// The server says that the project has none.
    Gone,
    /// There was no answer.
    Unreached,
    /// The server could not look or send it just now.
    Failed,
}

impl Without {
    fn of(refusal: Option<Refusal>) -> Self {
        match refusal.as_ref().map(|refusal| refusal.tag.as_str()) {
            Some("AssetProjectFaviconNotFoundError") => Self::Gone,
            Some(NOT_REACHED) => Self::Unreached,
            _ => Self::Failed,
        }
    }
}

/// The folder and the chosen file: another choice is another picture.
pub(super) type Key = (String, Option<String>);

fn key(project: &wire::Project) -> Key {
    (project.workspace_root.clone(), project.favicon_path.clone())
}

/// Whether an SVG has words that the app's Inter can set. One character that it lacks, such as an
/// emoji, would be drawn as an empty box, and Rune puts the words of a `foreignObject` or a
/// `textPath` in one straight line at its corner: such a file is better without its words. So is a
/// compressed one, which does not say.
fn has_words(file: &[u8]) -> bool {
    let Ok(file) = std::str::from_utf8(file) else {
        return false;
    };
    let misplaced = ["foreignObject", "textPath"];
    if !file.contains("text") || misplaced.iter().any(|one| file.contains(one)) {
        return false;
    }
    // Also those that are written as a number, `&#x1F680;`.
    let numbers = file.split("&#").skip(1).filter_map(|rest| {
        let (number, _) = rest.split_once(';')?;
        let code = match number.strip_prefix('x') {
            Some(hex) => u32::from_str_radix(hex, 16),
            None => number.parse(),
        };
        char::from_u32(code.ok()?)
    });
    let file = file.trim_start_matches('\u{FEFF}');
    let mut rare = { file.chars().chain(numbers) }
        .filter(|one| !one.is_ascii())
        .peekable();
    if rare.peek().is_none() {
        return true;
    }
    FontRef::new(native_inter_bytes(0)).is_ok_and(|font| {
        let known = font.charmap();
        rare.all(|one| known.map(one).is_some())
    })
}

/// The size and the pixels of an SVG, drawn by Rune, which fetches nothing the file names and knows
/// no font but those it is given: without one it leaves the words out. They are set in the app's
/// own Inter, regular or semibold, whatever font the file names.
pub(crate) fn svg(file: &[u8], side: u32) -> Option<(u32, u32, Vec<u8>)> {
    let plain = rune::SvgRasterOptions::new(side);
    if has_words(file) {
        let fonts = [0, 2].map(|weight| Arc::clone(native_inter_bytes(weight)));
        let options = { fonts.into_iter() }.fold(plain.clone(), |all, one| all.font_bytes(one));
        // Words can take a large file over one of Rune's limits: then it is drawn without them.
        if let Ok(drawn) = rune::svg_rgba_with_options(file, &options) {
            return Some(drawn);
        }
    }
    rune::svg_rgba_with_options(file, &plain).ok()
}

/// The pixels of a picture or an SVG.
pub(crate) fn drawn(file: &[u8], side: u32) -> Option<Decoded> {
    decode(file, side, side).or_else(|| {
        let (width, height, rgba) = svg(file, side)?;
        Some(Decoded {
            natural: (width, height),
            size: (width, height),
            rgba,
        })
    })
}

fn picture(file: &[u8]) -> Option<Decoded> {
    if file.len() > favicons::LARGEST_ICON {
        return None;
    }
    drawn(file, SIDE)
}

/// A picture up to this size is kept as it is.
const SMALL: usize = 2 * 1024;

/// The file that is kept of an icon: itself or a thumbnail of it, whichever is smaller. A thumbnail
/// is as large as the icon is ever drawn, and is made into pixels quicker at the next start. An SVG
/// stays as it is, for a later version may draw it better, unless it is too large to keep. Unlike the
/// web app's a thumbnail is made of that too: the other copies of the project would be drawn with an older
/// icon at each start until this one's server is there.
fn kept_file(file: &[u8], decoded: &Decoded) -> Option<Vec<u8>> {
    let is_svg = file.trim_ascii_start().starts_with(b"<") || file.starts_with(b"\xef\xbb\xbf");
    let as_it_is = if is_svg {
        favicons::LARGEST_KEPT
    } else {
        SMALL
    };
    let small = if file.len() > as_it_is {
        thumbnail(decoded).filter(|made| made.len() < file.len())
    } else {
        None
    };
    small.or_else(|| (file.len() <= favicons::LARGEST_KEPT).then(|| file.to_vec()))
}

fn thumbnail(decoded: &Decoded) -> Option<Vec<u8>> {
    let mut made = Vec::new();
    let mut encoder = png::Encoder::new(&mut made, decoded.size.0, decoded.size.1);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .ok()?
        .write_image_data(&decoded.rgba)
        .ok()?;
    Some(made)
}

fn pixels(decoded: &Decoded) -> Pixels {
    Pixels::from_rgba(decoded.size.0, decoded.size.1, decoded.rgba.clone())
}

/// What this device keeps of a folder's icon from now on.
enum Keep {
    /// This version of the file; one too large to keep drops the older.
    File(Version, Option<Vec<u8>>),
    /// The file that is kept already, of which the server says something else.
    Same(Version),
    Nothing,
}

/// The picture a server found, and what it says of the file.
#[derive(Clone, Copy)]
pub(crate) struct Found<'a> {
    pub(crate) icon: &'a Icon,
    pub(crate) version: &'a Version,
}

#[derive(Default)]
pub(super) struct Pictures {
    of: HashMap<Key, Picture>,
    /// The file behind each shown picture.
    versions: HashMap<Key, Version>,
    /// When each was last asked for; none, and it is asked for when there is a connection.
    asked: HashMap<Key, Option<Millis>>,
    /// Asked for since the last look, which is where the time is noted.
    fresh: HashSet<Key>,
    /// Asked for and not answered. What a start asks before there is a connection waits for it, and
    /// is not to be asked again when it opens. True where it was to be asked again meanwhile: that
    /// is made up for if no answer comes.
    under_way: HashMap<Key, bool>,
    /// What this device is to keep or drop at the next look.
    changes: Vec<(Key, Keep)>,
    /// Another one whenever a picture or what is known of its file is.
    state: Arc<()>,
}

impl Pictures {
    pub(super) fn of(&self, project: &wire::Project) -> Option<&Pixels> {
        self.icon(project)?.pixels()
    }

    fn icon(&self, project: &wire::Project) -> Option<&Icon> {
        match self.of.get(&key(project))? {
            Picture::Shown(icon) => Some(icon),
            Picture::Asked | Picture::Missing => None,
        }
    }

    pub(super) fn forget(&mut self, project: &wire::Project) {
        let key = key(project);
        self.of.remove(&key);
        self.versions.remove(&key);
        self.state = Arc::default();
        self.asked.remove(&key);
        self.fresh.remove(&key);
        self.under_way.remove(&key);
    }

    fn shown(&self, key: &Key) -> bool {
        matches!(self.of.get(key), Some(Picture::Shown(icon)) if !icon.is_broken())
    }

    fn show(&mut self, key: Key, icon: Icon, version: Version) {
        self.of.insert(key.clone(), Picture::Shown(icon));
        self.versions.insert(key, version);
        self.state = Arc::default();
    }

    /// The server named the file that is shown already. True when it did.
    fn heard_again(&mut self, key: &Key, version: &Version) -> bool {
        let known = self.versions.get(key);
        let Some(known) = known.filter(|one| self.shown(key) && one.revision == version.revision)
        else {
            return false;
        };
        let mut version = version.clone();
        // Git may only have been too slow this time.
        version.changed_at = version.changed_at.or(known.changed_at);
        if *known != version {
            self.versions.insert(key.clone(), version.clone());
            self.changes.push((key.clone(), Keep::Same(version)));
            self.state = Arc::default();
        }
        true
    }
}

impl Main {
    /// The picture that was found for the project, with its file.
    pub(crate) fn found_picture(&self, project: &wire::Project) -> Option<Found<'_>> {
        let pictures = &self.project_setup.pictures;
        Some(Found {
            icon: pictures.icon(project)?,
            version: pictures.versions.get(&key(project))?,
        })
    }

    /// The same as before while no picture has changed.
    pub(crate) fn project_pictures_state(&self) -> &Arc<()> {
        &self.project_setup.pictures.state
    }

    /// Asks for the pictures that are not known.
    pub(super) fn load_project_pictures(&mut self) {
        let wanted: Vec<Key> = { self.view.shell.projects.iter() }
            .filter(|one| {
                let chosen = one.project_icon.as_ref().and_then(Chosen::read);
                chosen.is_none() && !one.workspace_root.is_empty()
            })
            .map(|one| key(one))
            .filter(|key| !self.project_setup.pictures.of.contains_key(key))
            .collect();
        for key in wanted {
            self.load_project_picture(key);
        }
    }

    fn load_project_picture(&mut self, key: Key) {
        if let Some(again) = self.project_setup.pictures.under_way.get_mut(&key) {
            *again = true;
            return;
        }
        (self.project_setup.pictures.under_way).insert(key.clone(), false);
        let (cwd, path) = key.clone();
        let mut resource = json!({"_tag": "project-favicon", "cwd": cwd});
        if let Some(path) = path {
            resource["path"] = json!(path);
        }
        // What is shown stays while it is asked for again.
        if !self.project_setup.pictures.shown(&key) {
            let pictures = &mut self.project_setup.pictures.of;
            pictures.insert(key.clone(), Picture::Asked);
        }
        self.project_setup.pictures.fresh.insert(key.clone());
        let call = Call::read("assets.createUrl", json!({ "resource": resource }));
        self.call(call, move |main, answer| {
            let address = answer.as_ref().ok().and_then(attached::address);
            let Some(address) = address else {
                main.without_project_picture(key, &Without::of(answer.err()));
                return;
            };
            let Some(version) = answer.as_ref().ok().and_then(Version::read) else {
                // The address that stands for "there is none".
                main.without_project_picture(key, &Without::Gone);
                return;
            };
            if main.project_setup.pictures.heard_again(&key, &version) {
                main.project_setup.pictures.under_way.remove(&key);
                return;
            }
            let source = Source::Path(address.to_owned());
            main.get_file(source, picture, move |main, file| {
                let got = file.as_ref().ok().and_then(|file| {
                    let decoded = file.decoded.as_ref()?;
                    Some((pixels(decoded), kept_file(&file.bytes, decoded)))
                });
                match got {
                    Some((shown, kept)) => {
                        let pictures = &mut main.project_setup.pictures;
                        pictures.under_way.remove(&key);
                        pictures.show(key.clone(), Icon::new(shown), version.clone());
                        pictures.changes.push((key, Keep::File(version, kept)));
                    }
                    None => {
                        // A file that is no picture is as good as none.
                        let why = file
                            .map_or_else(|refusal| Without::of(Some(refusal)), |_| Without::Gone);
                        main.without_project_picture(key, &why);
                    }
                }
            });
        });
    }

    /// Asks for the small picture of a row of the dialog that takes one.
    pub(super) fn load_thumbnail(&mut self, cwd: String, path: String) {
        let Some(files) = &mut self.project_setup.files else {
            return;
        };
        files.thumbnails.insert(path.clone(), None);
        let resource = json!({"_tag": "draft-workspace-file", "cwd": cwd, "path": path});
        let call = Call::read("assets.createUrl", json!({ "resource": resource }));
        self.call(call, move |main, answer| {
            let Some(address) = answer.as_ref().ok().and_then(attached::address) else {
                return;
            };
            let source = Source::Path(address.to_owned());
            main.get_file(
                source,
                |file| drawn(file, SIDE),
                move |main, file| {
                    let decoded = file.as_ref().ok().and_then(|file| file.decoded.as_ref());
                    let Some(decoded) = decoded else {
                        return;
                    };
                    let (width, height) = decoded.size;
                    let pixels = Pixels::from_rgba(width, height, decoded.rgba.clone());
                    if let Some(files) = &mut main.project_setup.files
                        && files.cwd == cwd
                    {
                        files.thumbnails.insert(path, Some(pixels));
                    }
                },
            );
        });
    }

    /// Only "there is none" takes away what is shown. After any other failure it stays, and is asked
    /// for again as always; one that never came is asked for again when the list next changes if
    /// the server was not reached, else after half an hour.
    fn without_project_picture(&mut self, key: Key, why: &Without) {
        let pictures = &mut self.project_setup.pictures;
        let again = pictures.under_way.remove(&key) == Some(true);
        if again && !matches!(why, Without::Gone) {
            pictures.asked.insert(key.clone(), None);
        }
        match why {
            Without::Unreached | Without::Failed if pictures.shown(&key) => {}
            Without::Unreached => {
                pictures.of.remove(&key);
            }
            Without::Failed => {
                pictures.of.insert(key, Picture::Missing);
            }
            Without::Gone => {
                pictures.of.insert(key.clone(), Picture::Missing);
                pictures.versions.remove(&key);
                pictures.changes.push((key, Keep::Nothing));
                pictures.state = Arc::default();
            }
        }
    }

    /// Draws what this device kept, keeps what has arrived, and asks again for what is old.
    /// True when a picture is drawn that was not.
    pub(crate) fn follow_project_pictures(&mut self, icons: &Icons, now: Millis) -> bool {
        // By where the server is and not by the way to it: over SSH `origin` is a door here, which
        // has another port at each start, so nothing kept under it would be found again.
        let server = pull_sharing::address(self).to_owned();
        let server = server.as_str();
        for ((root, path), kept) in std::mem::take(&mut self.project_setup.pictures.changes) {
            let path = path.as_deref();
            icons.change_kept(|all| match &kept {
                Keep::File(version, Some(bytes)) => {
                    all.put(server, &root, path, version, bytes);
                    true
                }
                Keep::Same(version) => all.tell(server, &root, path, version),
                Keep::File(_, None) | Keep::Nothing => all.remove(server, &root, path),
            });
        }
        let connected = matches!(self.view.connection, Connection::Connected { .. });
        let shell = std::sync::Arc::clone(&self.view.shell);
        let mut drawn_now = false;
        let mut followed = HashSet::new();
        for project in &shell.projects {
            let chosen = project.project_icon.as_ref().and_then(Chosen::read);
            if chosen.is_some() || project.workspace_root.is_empty() {
                continue;
            }
            let key = key(project);
            followed.insert(key.clone());
            let pictures = &mut self.project_setup.pictures;
            if matches!(pictures.of.get(&key), Some(Picture::Shown(icon)) if icon.is_broken()) {
                icons.change_kept(|all| all.remove(server, &key.0, key.1.as_deref()));
                pictures.of.remove(&key);
                pictures.versions.remove(&key);
                pictures.asked.insert(key.clone(), None);
            }
            if matches!(pictures.of.get(&key), None | Some(Picture::Asked))
                && let Some(kept) = icons.kept(server, &key.0, key.1.as_deref())
            {
                let version = kept.version.clone();
                pictures.show(key.clone(), Icon::kept(kept), version);
                drawn_now = true;
            }
            if pictures.fresh.remove(&key) && connected {
                pictures.asked.insert(key, Some(now));
                continue;
            }
            if !connected {
                pictures.asked.insert(key, None);
                continue;
            }
            let due = match pictures.asked.get(&key) {
                None | Some(None) => true,
                Some(Some(asked)) => now - asked >= favicons::RENEW_AFTER_MS,
            };
            if due {
                self.load_project_picture(key.clone());
                let pictures = &mut self.project_setup.pictures;
                pictures.fresh.remove(&key);
                pictures.asked.insert(key, Some(now));
            }
        }
        // The time of one that is gone, or has an icon of its own now, would stay due for ever.
        (self.project_setup.pictures.asked).retain(|key, _| followed.contains(key));
        drawn_now
    }

    /// Asks for this project's picture again at the next look: its clone has moved on.
    pub(crate) fn stale_project_picture(&mut self, project: &str) {
        let mut projects = self.view.shell.projects.iter();
        if let Some(found) = projects.find(|one| one.id == project) {
            let key = key(found);
            // An answer that is under way may be about the clone as it was.
            self.project_setup.pictures.under_way.remove(&key);
            self.project_setup.pictures.asked.insert(key, None);
        }
    }

    /// When a picture is due to be asked for again.
    #[must_use]
    pub fn icons_due(&self) -> Option<Millis> {
        let asked = self.project_setup.pictures.asked.values().flatten();
        asked.min().map(|asked| asked + favicons::RENEW_AFTER_MS)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::app::Server;

    const PICTURE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8">
<rect width="8" height="8" fill="#c02"/></svg>"##;

    /// A tile with something white on it.
    fn tile(inside: &str) -> String {
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64">
<rect width="64" height="64" rx="14" fill="#dc2626"/><g fill="#ffffff">{inside}</g></svg>"##
        )
    }

    /// An icon as many projects have it: a letter in the fonts of whoever looks at it.
    fn lettered(letter: &str, font: &str) -> String {
        tile(&format!(
            r#"<text x="32" y="32" dy="0.35em" text-anchor="middle" {font} font-size="32">{letter}</text>"#
        ))
    }

    /// Where the white of the letter is, as left, top, right and bottom, and how much of it.
    fn white(drawn: &Decoded) -> Option<([usize; 4], usize)> {
        let width = drawn.size.0 as usize;
        let (pixels, _) = drawn.rgba.as_chunks::<4>();
        let white = { pixels.iter().enumerate() }
            .filter(|(_, pixel)| pixel.iter().all(|part| *part > 200))
            .map(|(at, _)| (at % width, at / width));
        let white: Vec<(usize, usize)> = white.collect();
        let across = || white.iter().map(|at| at.0);
        let down = || white.iter().map(|at| at.1);
        let bounds = [
            across().min()?,
            down().min()?,
            across().max()?,
            down().max()?,
        ];
        Some((bounds, white.len()))
    }

    #[test]
    fn the_letter_of_an_icon_is_drawn_whatever_font_it_names() {
        let list = "ui-sans-serif, system-ui, -apple-system, sans-serif";
        for font in [
            format!(r#"font-family="{list}""#),
            r#"font-family="No Such Font""#.to_owned(),
            r#"font-family="monospace""#.to_owned(),
            r#"font-family="serif""#.to_owned(),
            String::new(),
        ] {
            let drawn = drawn(lettered("A", &font).as_bytes(), SIDE).expect("a picture");
            assert_eq!(drawn.size, (SIDE, SIDE));
            let ([left, top, right, bottom], much) = white(&drawn).expect("a letter");
            assert!(much > 60, "{font}: {much}");
            // In the middle of the tile, as a browser has it.
            assert!((28..=35).contains(&usize::midpoint(left, right)), "{font}");
            assert!((28..=35).contains(&usize::midpoint(top, bottom)), "{font}");
            assert!((15..=30).contains(&(bottom - top)), "{font}");
        }
    }

    #[test]
    fn a_bold_letter_is_bolder() {
        let much = |weight: &str| {
            let file = lettered("A", &format!(r#"font-weight="{weight}""#));
            white(&drawn(file.as_bytes(), SIDE).expect("a picture")).map(|(_, much)| much)
        };
        assert!(much("600") > much("400"));
    }

    /// Never an empty box: the tile alone, as before there were fonts.
    #[test]
    fn words_that_inter_cannot_set_are_left_out() {
        let has_white = |file: &str| {
            let drawn = drawn(file.as_bytes(), SIDE).expect("a picture");
            white(&drawn).is_some()
        };
        for letter in ["É", "Ж", "&#x416;", "&#1046;"] {
            assert!(has_white(&lettered(letter, "")), "{letter}");
        }
        for letter in ["🚀", "&#x1F680;", "&#128640;", "文", "א"] {
            assert!(!has_white(&lettered(letter, "")), "{letter}");
        }
        let page = r#"<foreignObject width="64" height="64"><p>text</p></foreignObject>"#;
        assert!(!has_white(&tile(page)));
        let curve = r##"<path id="c" d="M8 40a24 24 0 0 1 48 0" fill="none"/>
<text x="8" y="40"><textPath href="#c">A</textPath></text>"##;
        assert!(!has_white(&tile(curve)));
    }

    /// The icons of all projects of all machines are kept in one file: it is to hold them.
    #[test]
    fn a_larger_icon_is_kept_as_small_as_it_is_drawn() {
        let side = 128;
        let mut file = Vec::new();
        let mut encoder = png::Encoder::new(&mut file, side, side);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut dice = 7_u32;
        let rgba: Vec<u8> = (0..side * side)
            .flat_map(|_| {
                dice = dice.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let [a, b, c, _] = dice.to_be_bytes();
                [a, b, c, 255]
            })
            .collect();
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&rgba).unwrap();
        writer.finish().unwrap();
        let shown = picture(&file).expect("a picture");
        let kept = kept_file(&file, &shown).expect("kept");
        assert!(
            kept.len() < file.len() / 2,
            "{} of {}",
            kept.len(),
            file.len()
        );
        let again = picture(&kept).expect("a picture");
        assert_eq!((again.size, again.rgba), (shown.size, shown.rgba));
        // An SVG is kept as it is, as long as it is not too large.
        let long = [PICTURE, b"<!--", &[b'x'; 10_000], b"-->"].concat();
        let drawn = picture(&long).expect("a picture");
        assert_eq!(kept_file(&long, &drawn), Some(long));
        let small = picture(PICTURE).expect("a picture");
        assert_eq!(kept_file(PICTURE, &small).as_deref(), Some(PICTURE));
    }

    /// A server over SSH is reached through a door on this computer with another port each time.
    #[test]
    fn a_picture_is_there_at_the_next_start_behind_another_door() {
        let folder = tempfile::tempdir().unwrap();
        let start = |port: u16, heard: Option<&[u8]>| {
            let icons = Icons::kept_in(folder.path().join("icons.json"));
            let mut main = Main::new(Server::Scripted(Vec::new()));
            main.origin = format!("http://127.0.0.1:{port}");
            main.sharing.saved = Some("http://reef.ssh.invalid".to_owned());
            let project = json!({"id": "p", "title": "one", "workspaceRoot": "/work/one"});
            let project = serde_json::from_value(project).unwrap();
            Arc::make_mut(&mut main.view.shell).projects = vec![Arc::new(project)];
            if let Some(file) = heard {
                let version = Version {
                    revision: "v1".to_owned(),
                    ..Version::default()
                };
                let picture = Keep::File(version, Some(file.to_vec()));
                let of = ("/work/one".to_owned(), None);
                main.project_setup.pictures.changes = vec![(of, picture)];
            }
            let drawn = main.follow_project_pictures(&icons, 0);
            // Pixels are made for what is drawn, not for all that is kept.
            let project = Arc::clone(&main.view.shell.projects[0]);
            let pictures = &main.project_setup.pictures;
            if let Some(icon) = pictures.icon(&project).cloned() {
                let of = key(&project);
                assert!(icon.0.pixels.get().is_none() && pictures.shown(&of));
                let is_drawn = main.project_picture(&project).is_some();
                assert_eq!(is_drawn, pictures.shown(&of));
                main.follow_project_pictures(&icons, 0);
                let kept = icons.kept("http://reef.ssh.invalid", "/work/one", None);
                assert_eq!(
                    kept.is_some(),
                    is_drawn,
                    "a broken one goes, and is got again"
                );
            }
            icons.write_now();
            drawn
        };
        assert!(!start(4001, None));
        start(4001, Some(PICTURE));
        assert!(start(4002, None), "drawn before the server is there");
        start(4003, Some(b"no picture"));
        assert!(!start(4004, None), "the broken one is gone");
    }
}
