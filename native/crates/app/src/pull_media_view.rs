//! The pictures of a pull request's page: in its texts, and for a changed picture of the diff the
//! picture as it stands in the commit that is shown (`PullRequestCodeTab.tsx`,
//! `imagePreviewUrl`; the host sends no diff of a picture).

use std::collections::HashMap;
use std::sync::Arc;

use rune::{El, Image, IntersectionEntry, IntersectionSpec, Tx, col, el, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Markdown};
use talia_native_client::commits::pulls::Detail;
use talia_native_client::pull_media;
use talia_native_client::pull_shelf::Miss;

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

/// The page that is shown, which the pictures are kept for.
fn page(main: &Main) -> String {
    main.shown_pull().map(|shown| shown.key).unwrap_or_default()
}

/// Gets the pictures of an element while it is on the screen, as `loading="lazy"` does.
fn wanting(shown: El, keys: Vec<Key>, unknown: Vec<String>) -> El {
    let Some(first) = keys.first() else {
        return shown;
    };
    let name = format!("{}\n{}", first.page, first.source);
    let shared: Arc<(String, Vec<Key>, Vec<String>)> = Arc::new((name, keys, unknown));
    let (seen, moved, gone) = (Arc::clone(&shared), Arc::clone(&shared), shared);
    shown
        .on_intersection(
            IntersectionSpec::new(),
            move |app: &mut App, entry: IntersectionEntry, _: &mut Tx| {
                let (name, keys, unknown) = &*seen;
                act(app, |main| {
                    if entry.is_intersecting {
                        main.see_pull_pictures(name, keys, unknown);
                    } else {
                        main.unsee_pull_pictures(name);
                    }
                });
            },
        )
        // A text that was changed while on the screen names others.
        .on_layout(move |app: &mut App, _| {
            let (name, keys, unknown) = &*moved;
            act(app, |main| {
                if main.pull_media.sees(name) {
                    main.see_pull_pictures(name, keys, unknown);
                }
            });
        })
        .on_unmount(move |app: &mut App, _| {
            act(app, |main| main.unsee_pull_pictures(&gone.0));
        })
}

/// Why some of a text's pictures are not there, and for those that failed the button to try again.
fn missed(look: &Look, main: &Main, keys: &[Key]) -> Vec<El> {
    let missing = |miss: Miss| -> Vec<Key> {
        let of = keys
            .iter()
            .filter(|key| main.pull_media.missing(key) == Some(miss));
        of.cloned().collect()
    };
    let said = |words: String| text(words).font(TINY).color(look.muted).role("status");
    let pictures = |count: usize| if count == 1 { "picture" } else { "pictures" };
    let mut lines = Vec::new();
    let failed = missing(Miss::Failed);
    if !failed.is_empty() {
        let count = failed.len();
        let words = format!("{count} {} could not be loaded", pictures(count));
        let again = Button::new("Try again")
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .on_press(move |app: &mut App| {
                act(app, |main| {
                    failed.iter().for_each(|key| main.retry_pull_picture(key));
                });
            });
        let line = row().key("failed-pictures").gap(8.0).items_center();
        lines.push(line.child(said(words)).child(again.build(&look.kit)));
    }
    let many = missing(Miss::TooMany).len();
    if many > 0 {
        let words = format!(
            "{many} more {} not loaded",
            match many {
                1 => "picture is",
                _ => "pictures are",
            }
        );
        lines.push(said(words).key("more-pictures"));
    }
    lines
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
        let plain = pull_media::placed(words).0;
        let markdown = pulled_markdown(look, key, &plain, &detail.provider);
        return built(look, tune(markdown, &plain));
    }
    let page = page(main);
    let of = {
        let (cwd, repository) = (detail.workspace_root.clone(), detail.repository.clone());
        move |source: &str| Key {
            page: page.clone(),
            cwd: cwd.clone(),
            repository: repository.clone(),
            source: source.to_owned(),
        }
    };
    let ready: HashMap<String, Image> = (sources.iter())
        .filter_map(|source| {
            let (image, _) = main.pull_media.ready(&of(source))?;
            Some((source.clone(), image.clone()))
        })
        .collect();
    let written = pull_media::shown(words, |address| ready.contains_key(address));
    let (written, links) = pull_media::placed(&written);
    let keys: Vec<Key> = sources.iter().map(|source| of(source)).collect();
    let lines = missed(look, main, &keys);
    let markdown = pulled_markdown(look, key.clone(), &written, &detail.provider)
        .images(move |source| ready.get(pull_media::source_of(source)).cloned())
        .image_frame(move |shown, frame| {
            let key = of(pull_media::source_of(frame.src));
            let alt = frame.alt.to_owned();
            let link = links.get(frame.src).cloned();
            let name = match (&link, frame.alt) {
                (Some(link), "") => format!("Open {link}"),
                (Some(link), alt) => format!("{alt}, opens {link}"),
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
    let unknown = pull_media::unknown(words);
    let mut shown = built(look, tune(markdown, &written));
    if !lines.is_empty() {
        shown = col()
            .key(format!("{key}-pictures"))
            .w_full()
            .gap(4.0)
            .child(shown);
        shown = lines.into_iter().fold(shown, El::child);
    }
    wanting(shown, keys, unknown)
}

/// What stands under a changed picture's name, in place of "No lines changed": the picture.
pub(crate) fn file(look: &Look, main: &Main, tab: &Code, file: &File) -> Option<El> {
    if !file.patch.hunks.is_empty()
        || file.change == "deleted"
        || !pull_media::previewed(&file.path)
        || !pull_media::drawable(&file.path)
    {
        return None;
    }
    let detail = main.pull_page()?.detail.as_ref()?;
    let sha = tab.commit().or(detail.head_sha.as_deref())?;
    let address = pull_media::raw_file(&detail.provider, &detail.url, sha, &file.path)?;
    let key = Key {
        page: page(main),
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
    } else {
        match main.pull_media.missing(&key) {
            Some(Miss::Failed) => {
                let again = key.clone();
                said("This image could not be loaded. Try again", "button")
                    .key("failed")
                    .focusable(true)
                    .on_press(move |app: &mut App| {
                        act(app, |main| main.retry_pull_picture(&again));
                    })
            }
            Some(Miss::TooMany) => {
                said("This image is not loaded: the page has too many.", "status").key("many")
            }
            Some(Miss::Other) => said("This image could not be loaded.", "alert").key("other"),
            None => said("Loading image\u{2026}", "status").key("loading"),
        }
    };
    let shown = col()
        .key(format!("pull-picture:{}", file.path))
        .w_full()
        .padding(12.0)
        .items_center()
        .child(shown);
    Some(wanting(shown, vec![key], Vec::new()))
}
