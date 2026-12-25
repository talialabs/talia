//! The pictures of projects that have no chosen icon: the server finds one in the project's
//! folder, or says there is none (`ProjectFavicon`'s automatic icon). The file stays on this
//! device, so that it is there at the next start, and is asked for again after half an hour, on a
//! new connection and when a clone moves on; the same version is not got again
//! (`projectFaviconCache`, `projectFaviconUrls`).

use std::collections::{HashMap, HashSet};

use rune::Pixels;
use serde_json::json;
use talia_native_client::attached::{self, Decoded, Source};
use talia_native_client::connection::State as Connection;
use talia_native_client::favicons;
use talia_native_client::project_setup::icon::Chosen;
use talia_native_client::time::Millis;
use talia_native_client::{Call, NOT_REACHED, wire};

use super::super::{Main, pull_sharing};
use crate::app::conversation::decode;
use crate::app::favicons::Icons;

/// A side of a picture in pixels: it is shown at sixteen points, on screens of up to four.
const SIDE: u32 = 64;

/// What is known of the picture of one folder.
pub(super) enum Picture {
    Asked,
    Shown(Pixels),
    Missing,
}

/// The folder and the chosen file: another choice is another picture.
pub(super) type Key = (String, Option<String>);

fn key(project: &wire::Project) -> Key {
    (project.workspace_root.clone(), project.favicon_path.clone())
}

/// An SVG is drawn by Rune, which fetches nothing it names.
pub(crate) fn drawn(file: &[u8], side: u32) -> Option<Decoded> {
    decode(file, side, side).or_else(|| {
        let options = rune::SvgRasterOptions::new(side);
        let (width, height, rgba) = rune::svg_rgba_with_options(file, &options).ok()?;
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

/// The file that is kept of an icon: itself when it is small, else a thumbnail of it. A large
/// SVG is not kept, as the web app's.
fn thumbnail(file: &[u8], decoded: &Decoded) -> Option<Vec<u8>> {
    if file.len() <= favicons::LARGEST_KEPT {
        return Some(file.to_vec());
    }
    rune::image::probe_raster(file, rune::image::ImageLimits::default()).ok()?;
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

/// A file to keep for a folder, or none to drop what is kept.
type Change = (Key, Option<(String, Vec<u8>)>);

#[derive(Default)]
pub(super) struct Pictures {
    of: HashMap<Key, Picture>,
    /// The version of the file behind each shown picture.
    revisions: HashMap<Key, String>,
    /// When each was last asked for; none, and it is asked for when there is a connection.
    asked: HashMap<Key, Option<Millis>>,
    /// Asked for since the last look, which is where the time is noted.
    fresh: HashSet<Key>,
    /// What this device is to keep or drop at the next look.
    changes: Vec<Change>,
}

impl Pictures {
    pub(super) fn of(&self, project: &wire::Project) -> Option<&Pixels> {
        match self.of.get(&key(project))? {
            Picture::Shown(pixels) => Some(pixels),
            Picture::Asked | Picture::Missing => None,
        }
    }

    pub(super) fn forget(&mut self, project: &wire::Project) {
        let key = key(project);
        self.of.remove(&key);
        self.revisions.remove(&key);
        self.asked.remove(&key);
        self.fresh.remove(&key);
    }

    fn shown(&self, key: &Key) -> bool {
        matches!(self.of.get(key), Some(Picture::Shown(_)))
    }
}

impl Main {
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
                let unreached = answer.is_err_and(|refusal| refusal.tag == NOT_REACHED);
                main.without_project_picture(key, unreached);
                return;
            };
            let Some(revision) = favicons::revision(address).map(str::to_owned) else {
                main.without_project_picture(key, false);
                return;
            };
            let pictures = &main.project_setup.pictures;
            if pictures.shown(&key) && pictures.revisions.get(&key) == Some(&revision) {
                return;
            }
            let source = Source::Path(address.to_owned());
            main.get_file(source, picture, move |main, file| {
                let got = file.as_ref().ok().and_then(|file| {
                    let decoded = file.decoded.as_ref()?;
                    Some((pixels(decoded), thumbnail(&file.bytes, decoded)))
                });
                match got {
                    Some((shown, kept)) => {
                        let pictures = &mut main.project_setup.pictures;
                        pictures.of.insert(key.clone(), Picture::Shown(shown));
                        pictures.revisions.insert(key.clone(), revision.clone());
                        let kept = kept.map(|bytes| (revision, bytes));
                        pictures.changes.push((key, kept));
                    }
                    None => {
                        let unreached = file.is_err_and(|refusal| refusal.tag == NOT_REACHED);
                        main.without_project_picture(key, unreached);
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

    /// Without an answer it is asked again when the list next changes.
    fn without_project_picture(&mut self, key: Key, unreached: bool) {
        let pictures = &mut self.project_setup.pictures;
        if unreached {
            if !pictures.shown(&key) {
                pictures.of.remove(&key);
            }
        } else {
            pictures.of.insert(key.clone(), Picture::Missing);
            pictures.revisions.remove(&key);
            pictures.changes.push((key, None));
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
            icons.change_kept(|all| match &kept {
                Some((revision, bytes)) => {
                    all.put(server, &root, path.as_deref(), revision, bytes);
                    true
                }
                None => all.remove(server, &root, path.as_deref()),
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
            if matches!(pictures.of.get(&key), None | Some(Picture::Asked))
                && let Some((revision, file)) = icons.kept(server, &key.0, key.1.as_deref())
            {
                if let Some(decoded) = picture(&file) {
                    let shown = Picture::Shown(pixels(&decoded));
                    pictures.of.insert(key.clone(), shown);
                    pictures.revisions.insert(key.clone(), revision);
                    drawn_now = true;
                } else {
                    icons.change_kept(|all| all.remove(server, &key.0, key.1.as_deref()));
                }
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
                let picture = ("v1".to_owned(), file.to_vec());
                let of = ("/work/one".to_owned(), None);
                main.project_setup.pictures.changes = vec![(of, Some(picture))];
            }
            main.follow_project_pictures(&icons, 0)
        };
        assert!(!start(4001, None));
        start(4001, Some(PICTURE));
        assert!(start(4002, None), "drawn before the server is there");
    }
}
