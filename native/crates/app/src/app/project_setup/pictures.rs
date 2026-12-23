//! The pictures of projects that have no chosen icon: the server finds one in the project's
//! folder, or says there is none (`ProjectFavicon`'s automatic icon).

use std::collections::HashMap;

use rune::Pixels;
use serde_json::json;
use talia_native_client::attached::{self, Decoded, Source};
use talia_native_client::project_setup::icon::Chosen;
use talia_native_client::{Call, NOT_REACHED, wire};

use super::super::Main;
use crate::app::conversation::decode;

/// A side of a picture in pixels: it is shown at sixteen points, on screens of up to four.
const SIDE: u32 = 64;
/// The last part of the address of a folder that has no picture.
const NONE_THERE: &str = "project-favicon-missing";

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

fn drawn(file: &[u8]) -> Option<Decoded> {
    decode(file, SIDE, SIDE).or_else(|| {
        let options = rune::SvgRasterOptions::new(SIDE);
        let (width, height, rgba) = rune::svg_rgba_with_options(file, &options).ok()?;
        Some(Decoded {
            natural: (width, height),
            size: (width, height),
            rgba,
        })
    })
}

#[derive(Default)]
pub(super) struct Pictures(HashMap<Key, Picture>);

impl Pictures {
    pub(super) fn of(&self, project: &wire::Project) -> Option<&Pixels> {
        match self.0.get(&key(project))? {
            Picture::Shown(pixels) => Some(pixels),
            Picture::Asked | Picture::Missing => None,
        }
    }

    pub(super) fn forget(&mut self, project: &wire::Project) {
        self.0.remove(&key(project));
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
            .filter(|key| !self.project_setup.pictures.0.contains_key(key))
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
        let pictures = &mut self.project_setup.pictures.0;
        pictures.insert(key.clone(), Picture::Asked);
        let call = Call::read("assets.createUrl", json!({ "resource": resource }));
        self.call(call, move |main, answer| {
            let address = answer.as_ref().ok().and_then(attached::address);
            let Some(address) = address else {
                let unreached = answer.is_err_and(|refusal| refusal.tag == NOT_REACHED);
                main.without_project_picture(key, unreached);
                return;
            };
            if address.rsplit('/').next() == Some(NONE_THERE) {
                main.without_project_picture(key, false);
                return;
            }
            let source = Source::Path(address.to_owned());
            main.get_file(source, drawn, move |main, file| {
                let decoded = file.as_ref().ok().and_then(|file| file.decoded.as_ref());
                match decoded {
                    Some(decoded) => {
                        let (width, height) = decoded.size;
                        let pixels = Pixels::from_rgba(width, height, decoded.rgba.clone());
                        let pictures = &mut main.project_setup.pictures.0;
                        pictures.insert(key, Picture::Shown(pixels));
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
            main.get_file(source, drawn, move |main, file| {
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
            });
        });
    }

    /// Without an answer it is asked again when the list next changes.
    fn without_project_picture(&mut self, key: Key, unreached: bool) {
        let pictures = &mut self.project_setup.pictures.0;
        if unreached {
            pictures.remove(&key);
        } else {
            pictures.insert(key, Picture::Missing);
        }
    }
}
