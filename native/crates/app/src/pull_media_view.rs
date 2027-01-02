//! The pictures of a pull request's page: in its texts, and for a changed picture of the diff the
//! picture as it stands in the commit that is shown (`PullRequestCodeTab.tsx`,
//! `imagePreviewUrl`; the host sends no diff of a picture).

use std::collections::HashMap;
use std::sync::Arc;

use rune::{El, Image, IntersectionEntry, IntersectionSpec, Tx, col, el, row};
use rune_kit::Markdown;
use talia_native_client::commits::pulls::Detail;
use talia_native_client::pictures::held::{self, Held, Place};
use talia_native_client::pull_shelf::{MOST_PER_PAGE, Miss};
use talia_native_client::unloaded::Unloaded;
use talia_native_client::{pull_html, pull_media};

use crate::app::pull_code::{Code, File};
use crate::app::pull_media::Key;
use crate::app::{App, Main};
use crate::git_actions::pull::{built, pulled_markdown};
use crate::late::{self, Stand, Told, What};
use crate::look::Look;
use crate::media::{self, lined};
use crate::pane_view;

/// The highest a changed picture stands in the diff.
const TALLEST: f32 = 360.0;

/// The room of a text that was not laid out yet.
const ROOM: f32 = 480.0;
/// The narrowest a picture gets in a table, where it is that wide itself.
const NARROWEST: f32 = 64.0;
/// What a cell keeps beside its words, and about how wide a letter is: both a little more than
/// they are, as a picture that fills its cell to the point has an empty line under it.
const CELL_PADDING: f32 = 26.0;
const LETTER: f32 = 8.0;

fn act(app: &mut App, run: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        run(main);
    }
}

/// The page that is shown, which the pictures are kept for.
fn page(main: &Main) -> String {
    main.shown_pull().map(|shown| shown.key).unwrap_or_default()
}

/// What tells an element from the others: two panes, or two texts that begin alike, are not one
/// another.
fn named(main: &Main, element: &str) -> String {
    format!("{:?}\n{}\n{element}", main.pane(), page(main))
}

/// Gets the pictures of an element while it is on the screen, as `loading="lazy"` does.
/// `element` tells it from the others of its page.
fn wanting(main: &Main, element: &str, shown: El, keys: Vec<Key>, unknown: Vec<String>) -> El {
    let name = named(main, element);
    let shared: Arc<(String, Vec<Key>, Vec<String>)> = Arc::new((name, keys, unknown));
    let (seen, moved, gone) = (Arc::clone(&shared), Arc::clone(&shared), shared);
    // What comes into sight is said to no pane, and the keyboard may be in another one, or on
    // another server.
    let pane = main.pane();
    shown
        .on_intersection(
            IntersectionSpec::new(),
            move |app: &mut App, entry: IntersectionEntry, _: &mut Tx| {
                let (name, keys, unknown) = &*seen;
                pane_view::act_in(app, pane, |app| {
                    act(app, |main| {
                        if entry.is_intersecting {
                            main.see_pull_pictures(name, keys, unknown);
                        } else {
                            main.unsee_pull_pictures(name);
                        }
                    });
                });
            },
        )
        // A text that was changed while on the screen names others.
        .on_layout(move |app: &mut App, [_, _, wide, _]: [f32; 4]| {
            let (name, keys, unknown) = &*moved;
            pane_view::act_in(app, pane, |app| {
                act(app, |main| main.pull_media.set_room(name, wide));
            });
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

/// The key of what holds a text and its pictures.
fn text_place(key: &str) -> String {
    format!("{key}-pictures")
}

/// The button that gets `keys` again, which leaves the keyboard to `place` when it goes.
fn again(look: &Look, what: What, asked: bool, keys: Vec<Key>, place: &str) -> El {
    let still = keys.clone();
    let button = late::retry(look.paint(), what, asked, move |main| {
        for key in &keys {
            main.retry_pull_picture(key);
        }
    });
    late::to_place(button, place, move |main| {
        still.iter().any(|key| {
            main.offers_pull_picture(key) || main.pull_media.missing(key) == Some(Miss::NoRoom)
        })
    })
}

/// Why some of a text's pictures are not there, and for those that can be tried again the button.
/// `over` of them are past what one page gets, and `place` is the key of what holds the text.
fn missed(look: &Look, main: &Main, keys: &[Key], over: usize, place: &str) -> Vec<El> {
    let missing = |miss: Miss| -> Vec<Key> {
        let of = keys
            .iter()
            .filter(|key| main.pull_media.missing(key) == Some(miss));
        of.cloned().collect()
    };
    let pictures = |count: usize| if count == 1 { "image" } else { "images" };
    let mut lines = Vec::new();
    // What waits for the connection, what can be tried again, and what is gone for good.
    let mut groups: [(Vec<Key>, Stand); 3] = Default::default();
    for key in { keys.iter() }.filter(|key| main.pull_media.lost(key).is_some()) {
        let stand = main.pull_picture_stand(key);
        let group = match &stand.why {
            None if !stand.away => continue,
            None => 0,
            Some(why) if why.again => 1,
            Some(_) => 2,
        };
        let (keys, all) = &mut groups[group];
        match (&mut all.why, stand.why) {
            // Each is a sentence of the one line.
            (Some(all), Some(why)) if !all.why.contains(&why.why) => {
                let end = if all.why.ends_with(['.', '!', '?', '…']) {
                    ""
                } else {
                    "."
                };
                all.why = format!("{}{end} {}", all.why, why.why);
            }
            (Some(_), _) => {}
            (all, why) => *all = why,
        }
        // It is pressed again as long as one of them can be.
        all.asked = stand.asked && (keys.is_empty() || all.asked);
        all.away |= stand.away;
        keys.push(key.clone());
    }
    let names = ["waiting-pictures", "failed-pictures", "gone-pictures"];
    for ((keys, stand), name) in groups.into_iter().zip(names) {
        if keys.is_empty() {
            continue;
        }
        let what = What::Images(keys.len());
        let Some(told) = late::told(what, &stand) else {
            continue;
        };
        let retry = { told.retry }.map(|asked| again(look, what, asked, keys, place));
        lines.push(late::line(look, name, &told, retry));
    }
    let large = missing(Miss::NoRoom);
    if !large.is_empty() {
        let count = large.len();
        let told = Told::plain(&format!(
            "{count} {} too large to load beside the others",
            pictures(count)
        ));
        let retry = again(look, What::Images(count), false, large, place);
        lines.push(late::line(look, "large-pictures", &told, Some(retry)));
    }
    let many = missing(Miss::TooMany).len() + over;
    if many > 0 {
        let is = if many == 1 { "is" } else { "are" };
        let words = format!("{many} more {} {is} not loaded", pictures(many));
        lines.push(late::line(
            look,
            "more-pictures",
            &Told::plain(&words),
            None,
        ));
    }
    lines
}

/// A text of the page, with its pictures.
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
    let read = pull_html::read(words);
    let words = &*held::unforged(&read.words);
    let mut sources = if words.contains("![") || words.contains('<') || words.contains("http") {
        pull_media::sources(words)
    } else {
        Vec::new()
    };
    // `room` is that of a text with pictures in it, whose tables are laid out in just that: no
    // column gets narrower than its picture then.
    let styled = |markdown: Markdown, room: Option<f32>| {
        let mut style = look.markdown.clone();
        if read.headless {
            // The first row of its table is one like the others.
            style = style.table_header_fill(look.line.alpha(0.0));
        }
        match room {
            Some(room) => markdown.scroll_wide(true).style(style.text_width(room)),
            None => markdown.style(style),
        }
    };
    if sources.is_empty() {
        let plain = pull_media::placed(words);
        let markdown = styled(pulled_markdown(look, key, &plain, &detail.provider), None);
        return built(look, tune(markdown, &plain));
    }
    // No text gets more than a page does, so no more is looked at.
    let over = sources.len().saturating_sub(MOST_PER_PAGE);
    sources.truncate(MOST_PER_PAGE);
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
    let written = pull_media::placed(&written);
    let keys: Vec<Key> = sources.iter().map(|source| of(source)).collect();
    let place = text_place(&key);
    let lines = missed(look, main, &keys, over, &place);
    // The toolkit draws a picture that is alone in its paragraph. Any other stands in its line.
    let room = main.pull_media.room(&named(main, &key)).unwrap_or(ROOM);
    let lined = lined::of(&written, |one| {
        let image = ready
            .get(&one.source)
            .filter(|_| one.place != Place::Alone)?;
        let pixels = pixels(image)?;
        let size = read.sizes.get(&one.source);
        let wide = size.map_or(pixels[0], |size| size.wide(pixels));
        let wide = wide.min(most(one, room));
        Some((image.clone(), (wide, wide * pixels[1] / pixels[0])))
    });
    let marked = lined.as_ref().map_or(&*written, |lined| &lined.words);
    let opened = of.clone();
    let sizes = read.sizes.clone();
    let markdown = pulled_markdown(look, key.clone(), marked, &detail.provider)
        .images(move |source| ready.get(source).cloned())
        .image_frame(move |shown, frame| {
            let size = sizes.get(frame.src).zip(pixels(frame.image));
            let shown = match size {
                Some((size, pixels)) => shown.max_w(size.wide(pixels)),
                None => shown,
            };
            pressed(shown, opened(frame.src), frame.alt, None)
        });
    let mut markdown = styled(tune(markdown, marked), lined.as_ref().map(|_| room));
    if let Some(lined) = lined {
        markdown = lined.drawn(markdown, of(""), move |shown| {
            let one = &shown.one;
            let link = { one.link.clone() }.filter(|link| !pull_media::itself(link, &one.source));
            let picture = lined::sized(&shown.image, shown.size);
            let own = format!("picture-{}", shown.at);
            pressed(picture, of(&one.source), &one.alt, link).key(own)
        });
    }
    let unknown = pull_media::unknown(words);
    // Always there, so that what the words hold keeps its place when a line comes or goes.
    let shown = late::holds(main, col().role("group"), &place)
        .key(place)
        .gap(4.0)
        .child(built(look, markdown))
        .children(lines);
    // Its width is the room its pictures have, never what they take.
    wanting(main, &key, shown.w_full(), keys, unknown)
}

fn pixels(image: &Image) -> Option<[f32; 2]> {
    #[expect(clippy::cast_precision_loss, reason = "sizes of pictures")]
    let pixels = image.size()?.map(|side| side.max(1) as f32);
    Some(pixels)
}

/// The widest a picture in a line may be in a text of this width: in a table the columns with
/// pictures share what the words of the others leave.
fn most(one: &Held, room: f32) -> f32 {
    let Some(table) = one.table else { return room };
    #[expect(clippy::cast_precision_loss, reason = "counts of columns and letters")]
    let [columns, pictured, letters] =
        [table.columns, table.pictured.max(1), table.letters].map(|count| count as f32);
    ((room - letters * LETTER - columns * CELL_PADDING) / pictured).max(NARROWEST)
}

/// A picture that a press opens: where its link leads, else large.
fn pressed(shown: El, key: Key, alt: &str, link: Option<String>) -> El {
    let name = match (&link, alt) {
        (Some(link), "") => format!("Open {link}"),
        (Some(link), alt) => format!("{alt}, opens {link}"),
        (None, "") => "Preview image".to_owned(),
        (None, alt) => format!("Preview {alt}"),
    };
    let alt = alt.to_owned();
    shown
        .key("picture")
        .role(if link.is_some() { "link" } else { "button" })
        .focusable(true)
        .label(name)
        .on_press(move |app: &mut App, tx: &mut Tx| match &link {
            Some(link) => crate::git_actions::pull::follow(app, link, tx),
            None => act(app, |main| main.open_pull_picture(&key, &alt)),
        })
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
    let element = format!("pull-picture:{}", file.path);
    // One key whatever stands there, for the keyboard.
    let place = format!("{element}:place");
    let shown = if let Some((image, _)) = main.pull_media.ready(&key) {
        let [width, height] = image.size().unwrap_or([1, 1]);
        #[expect(clippy::cast_precision_loss, reason = "sizes of pictures")]
        let (width, height) = (width.max(1) as f32, height.max(1) as f32);
        let open = key.clone();
        let path = file.path.clone();
        media::stands(el())
            .key(place)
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
        let name = file.path.rsplit('/').next().unwrap_or(&file.path);
        let what = What::Image(name);
        let stand = main.pull_picture_stand(&key);
        let told = late::told(what, &stand);
        let (told, retry) = match (told, main.pull_media.missing(&key)) {
            (Some(told), _) => {
                let retry =
                    { told.retry }.map(|asked| again(look, what, asked, vec![key.clone()], &place));
                (told, retry)
            }
            (None, Some(Miss::NoRoom)) => {
                let told = Told::plain("This image is too large to load now.");
                let retry = again(look, what, false, vec![key.clone()], &place);
                (told, Some(retry))
            }
            (None, Some(Miss::TooMany)) => {
                let words = "This image is not loaded: the page has too many.";
                (Told::plain(words), None)
            }
            (None, Some(Miss::Other)) => {
                let why = Stand {
                    why: Some(Unloaded::for_good("It is not an image.")),
                    ..Stand::default()
                };
                let told = late::told(what, &why);
                (told.unwrap_or_else(|| Told::plain("")), None)
            }
            (None, _) => (Told::plain("Loading image\u{2026}"), None),
        };
        let line = late::line(look, "pull-picture-late", &told, retry);
        // No wider than the panel, so that the words wrap and the button stays in reach.
        let room = media::stands(row()).max_w_full().min_h(late::LINE);
        late::holds(main, room.items_center(), &place)
            .key(place)
            .child(line.min_w(0.0).shrink())
    };
    let shown = col()
        .key(element.clone())
        .w_full()
        .padding(12.0)
        .items_center()
        .child(shown);
    Some(wanting(main, &element, shown, vec![key], Vec::new()))
}
