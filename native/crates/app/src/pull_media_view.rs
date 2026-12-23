//! The pictures of a pull request's page: in its texts, and for a changed picture of the diff the
//! picture as it stands in the commit that is shown (`PullRequestCodeTab.tsx`,
//! `imagePreviewUrl`; the host sends no diff of a picture).

use std::collections::HashMap;

use rune::{El, Image, Tx, col, el, text};
use rune_kit::Markdown;
use talia_native_client::commits::pulls::Detail;
use talia_native_client::pull_media;

use crate::app::pull_code::{Code, File};
use crate::app::pull_media::Key;
use crate::app::{App, Main};
use crate::git_actions::pull::{built, pulled_markdown};
use crate::look::{Look, TINY};

/// The highest a changed picture stands in the diff.
const TALLEST: f32 = 360.0;

fn act(app: &mut App, run: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        run(main);
    }
}

/// Gets the pictures of an element when it is on screen.
fn wanting(shown: El, keys: Vec<Key>) -> El {
    let again = keys.clone();
    shown
        .on_mount(move |app: &mut App, _| {
            act(app, |main| {
                again.iter().for_each(|key| main.retry_pull_picture(key));
            });
        })
        .on_layout(move |app: &mut App, _| {
            act(app, |main| {
                keys.iter()
                    .for_each(|key| main.want_pull_picture(key.clone()));
            });
        })
}

/// A text of the page, as `git_actions::pull::pulled` draws it, with its pictures.
pub(crate) fn pulled(look: &Look, main: &Main, detail: &Detail, key: String, words: &str) -> El {
    pulled_tuned(look, main, detail, key, words, |markdown, _| markdown)
}

/// The same, with more to be said to the markdown of the words as they are drawn.
pub(crate) fn pulled_tuned(
    look: &Look,
    main: &Main,
    detail: &Detail,
    key: String,
    words: &str,
    tune: impl FnOnce(Markdown, &str) -> Markdown,
) -> El {
    let sources = if words.contains("![") || words.contains('<') || words.contains("http") {
        pull_media::sources(words)
    } else {
        Vec::new()
    };
    if sources.is_empty() {
        let markdown = pulled_markdown(look, key, words, &detail.provider);
        return built(look, tune(markdown, words));
    }
    let of = |source: &str| Key {
        cwd: detail.workspace_root.clone(),
        repository: detail.repository.clone(),
        source: source.to_owned(),
    };
    let ready: HashMap<String, Image> = (sources.iter())
        .filter_map(|source| {
            let (image, _) = main.pull_media.ready(&of(source))?;
            Some((source.clone(), image.clone()))
        })
        .collect();
    let written = pull_media::shown(words, |address| ready.contains_key(address));
    let keys: Vec<Key> = sources.iter().map(|source| of(source)).collect();
    let links: HashMap<String, String> = pull_media::linked(&written).into_iter().collect();
    let (cwd, repository) = (detail.workspace_root.clone(), detail.repository.clone());
    let markdown = pulled_markdown(look, key, &written, &detail.provider)
        .images(move |source| ready.get(source).cloned())
        .image_frame(move |shown, frame| {
            let key = Key {
                cwd: cwd.clone(),
                repository: repository.clone(),
                source: frame.src.to_owned(),
            };
            let alt = frame.alt.to_owned();
            let link = links.get(frame.src).cloned();
            let name = match (&link, frame.alt) {
                (Some(link), "") => link.clone(),
                (Some(_), alt) => alt.to_owned(),
                (None, "") => "Preview image".to_owned(),
                (None, alt) => format!("Preview {alt}"),
            };
            shown
                .key("picture")
                .role(if link.is_some() { "link" } else { "button" })
                .focusable(true)
                .label(name)
                .on_press(move |app: &mut App, tx: &mut Tx| match &link {
                    Some(link) => crate::git_actions::pull::follow(app, link, tx),
                    None => act(app, |main| main.open_pull_picture(&key, &alt)),
                })
        });
    wanting(built(look, tune(markdown, &written)), keys)
}

/// What stands under a changed picture's name, in place of "No lines changed": the picture.
pub(crate) fn file(look: &Look, main: &Main, tab: &Code, file: &File) -> Option<El> {
    if !file.patch.hunks.is_empty()
        || file.change == "deleted"
        || !pull_media::previewed(&file.path)
    {
        return None;
    }
    let detail = main.pull_page()?.detail.as_ref()?;
    let sha = tab.commit().or(detail.head_sha.as_deref())?;
    let address = pull_media::raw_file(&detail.provider, &detail.url, sha, &file.path)?;
    let key = Key {
        cwd: detail.workspace_root.clone(),
        repository: detail.repository.clone(),
        source: address,
    };
    let said = |words: &str, role: &'static str| {
        text(words.to_owned())
            .font(TINY)
            .color(look.muted)
            .role(role)
    };
    let shown = if let Some((image, _)) = main.pull_media.ready(&key) {
        let [width, height] = image.size().unwrap_or([1, 1]);
        #[expect(clippy::cast_precision_loss, reason = "sizes of pictures")]
        let (width, height) = (width.max(1) as f32, height.max(1) as f32);
        let open = key.clone();
        let path = file.path.clone();
        el().key("image")
            .role("button")
            .focusable(true)
            .label(format!("Preview {}", file.path))
            .w_full()
            .max_w(width.min(TALLEST * width / height))
            .pixels(image.pixels())
            .radius(4.0)
            .on_press(move |app: &mut App| {
                act(app, |main| main.open_pull_picture(&open, &path));
            })
    } else if main.pull_media.failed(&key) {
        said("This image could not be loaded.", "alert").key("failed")
    } else {
        said("Loading image\u{2026}", "status").key("loading")
    };
    let shown = col()
        .key(format!("pull-picture:{}", file.path))
        .w_full()
        .padding(12.0)
        .items_center()
        .child(shown);
    Some(wanting(shown, vec![key]))
}
