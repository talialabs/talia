//! The links of an answer: what a press does, the chip of a thread link and the card under the
//! pointer (`MarkdownAnchor`, `MarkdownThreadLink`, `PullRequestLinkPreview`, `IssueLinkPreview`,
//! `ThreadChipHoverCard`). The state is [`crate::app::links`].

use std::collections::{BTreeMap, BTreeSet, hash_map::DefaultHasher};
use std::hash::{Hash as _, Hasher as _};
use std::rc::Rc;

use rune::{Color, El, Icon, PillStyle, Pixels, PointerPress, Tx, col, icon, row, text};
use rune_kit::{HoverCard, Markdown, Placement};
use talia_native_client::code_path;
use talia_native_client::issues::{Actor, ago};
use talia_native_client::link_subject::{Comment, Commit, Subject};
use talia_native_client::links::{self as read, Preview};
use talia_native_client::wire;

use crate::agent_sign;
use crate::app::links::{Followed, Named, Read, Said, WAKE};
use crate::app::notices::Notice;
use crate::app::{App, Main};
use crate::composer;
use crate::icons;
use crate::issues_view::{avatar, state_sign};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};
use crate::project_setup_view::icon;

/// The key of the card.
const CARD: &str = "link-card";

/// [`Said`], kept by what is pressed later.
struct Stands {
    item: Option<Rc<str>>,
    beside: Option<Rc<str>>,
}

impl Stands {
    fn of(said: Said) -> Self {
        Self {
            item: said.item.map(Into::into),
            beside: said.beside.map(Into::into),
        }
    }

    fn said(&self) -> Said<'_> {
        Said {
            item: self.item.as_deref(),
            beside: self.beside.as_deref(),
        }
    }
}

/// The link's handlers and the chips of thread links, on a message's words.
pub fn wire(look: &Look, main: &Main, said: Said, words: &str, markdown: Markdown) -> Markdown {
    wire_with(
        look,
        main,
        said,
        words,
        markdown,
        Rc::default(),
        BTreeMap::new(),
        |_, _, _| {},
    )
}

/// [`wire`], with `chips` beside the links: by address, what `open` is given on a press.
#[expect(
    clippy::too_many_arguments,
    reason = "what the words of one message are drawn with"
)]
pub(crate) fn wire_with(
    look: &Look,
    main: &Main,
    said: Said,
    words: &str,
    markdown: Markdown,
    chips: Rc<BTreeMap<String, String>>,
    signs: BTreeMap<String, &'static Icon>,
    open: fn(&mut App, &str, &mut Tx),
) -> Markdown {
    let mut own = DefaultHasher::new();
    let signed = signs.keys().collect::<Vec<_>>();
    (&chips, signed, look.kit.dark, said.item, said.beside).hash(&mut own);
    let own = own.finish();
    let origin = Some(main.origin.clone()).filter(|origin| !origin.is_empty());
    let origins: Vec<String> = origin.into_iter().collect();
    let named: Vec<&str> = origins.iter().map(String::as_str).collect();
    let links = read::thread_links(words, &named);
    let projects: BTreeMap<&str, &wire::Project> = links
        .iter()
        .filter_map(|link| Some((link.thread.as_str(), main.chip_project(link)?)))
        .collect();
    // A thread that was given with a message is a chip there, with its project's icon too.
    let threads: BTreeMap<&str, &wire::Project> = chips
        .iter()
        .filter_map(|(url, target)| {
            let thread = target.strip_prefix("thread ")?;
            Some((url.as_str(), main.project_of_thread(thread)?))
        })
        .collect();
    let gone: BTreeSet<String> = links
        .iter()
        .filter(|link| main.thread_chip(link, None).1)
        .map(|link| link.thread.clone())
        .collect();
    let (pressed, hovered, menued) = (chips.clone(), chips.clone(), chips.clone());
    let (pressed_in, menu_of) = (Stands::of(said), Stands::of(said));
    let markdown = markdown
        .on_link_tx(
            move |app: &mut App, url: &str, tx: &mut Tx| match pressed.get(url) {
                Some(target) => open(app, target, tx),
                None => press_of(app, pressed_in.said(), url, tx),
            },
        )
        .on_link_key(own)
        // A chip has no card and no menu of a link.
        .on_link_hover(move |app: &mut App, url: Option<&str>, rect, tx: &mut Tx| {
            let link = url.filter(|url| !hovered.contains_key(*url));
            hover(app, link, rect, tx);
        })
        .on_link_hover_key(own)
        .on_link_secondary(move |app: &mut App, url: &str, at, _: &mut Tx| {
            if !menued.contains_key(url) {
                secondary_of(app, menu_of.said(), url, at);
            }
        })
        .on_link_secondary_key(own);
    let markdown = code_paths(look, main, said.beside, words, markdown);
    if chips.is_empty()
        && signs.is_empty()
        && !words.contains("t3-thread:")
        && !words.contains("/threads/")
        && !origins.iter().any(|origin| words.contains(origin))
    {
        return markdown;
    }
    let mut key = DefaultHasher::new();
    let drawn: BTreeMap<&str, _> = projects
        .iter()
        .map(|(thread, project)| (*thread, icon::version(main, &project.id)))
        .collect();
    let chipped: BTreeMap<&str, _> = threads
        .iter()
        .map(|(url, project)| (*url, icon::version(main, &project.id)))
        .collect();
    (&origins, &gone, &drawn, &chipped, own).hash(&mut key);
    // The project's icon before the title, as the web app's chip has it.
    let marks: BTreeMap<String, Pixels> = projects
        .iter()
        .filter_map(|(thread, project)| {
            let mark = icon::mark(look, main, project)?;
            Some(((*thread).to_owned(), mark))
        })
        .collect();
    let chip_marks: BTreeMap<String, Pixels> = threads
        .iter()
        .filter_map(|(url, project)| Some(((*url).to_owned(), icon::mark(look, main, project)?)))
        .collect();
    let (bg, ring, muted) = (look.bubble, look.edge, look.muted);
    let held = look.hover;
    markdown
        .link_pill(move |url| {
            let sign = signs.get(url);
            if sign.is_some() || chips.contains_key(url) {
                let style = PillStyle::new().bg(held).radius(4.0);
                let style = sign.map_or(style, |sign| style.icon(sign));
                return Some((style, chip_marks.get(url).cloned()));
            }
            let origins: Vec<&str> = origins.iter().map(String::as_str).collect();
            let link = read::thread_link(url, &origins)?;
            let style = PillStyle::new()
                .bg(bg)
                .ring(ring, 1.0)
                .radius(6.0)
                .icon(&icons::MESSAGES);
            let style = if gone.contains(&link.thread) {
                style.fg(muted)
            } else {
                style
            };
            Some((style, marks.get(&link.thread).cloned()))
        })
        .link_pill_key(key.finish())
}

/// Inline code that names a file is a link to it, as in the web app.
fn code_paths(
    look: &Look,
    main: &Main,
    beside: Option<&str>,
    words: &str,
    markdown: Markdown,
) -> Markdown {
    let Some(cwd) = main.link_folder(beside) else {
        return markdown;
    };
    let config = main.server_config().value();
    let home = config["homeDirectory"].as_str().map(str::to_owned);
    let drives = config["environment"]["capabilities"]["windowsDrivePaths"] != false;
    let link = move |code: &str| code_path::link(code, &cwd, home.as_deref(), drives);
    // Words with such a link are parsed anew at every draw, so only those that have one. Every
    // code span is one of the pieces between backticks.
    let mut pieces = words.split('`').skip(1);
    if !pieces.any(|piece| link(piece).is_some()) {
        return markdown;
    }
    markdown.code_link(look.link, link)
}

/// With ⌘ or another of the keys, a web page goes to the browser.
pub(crate) fn press(app: &mut App, url: &str, tx: &mut Tx) {
    press_of(app, Said::default(), url, tx);
}

/// [`press`] on a link in a message.
fn press_of(app: &mut App, said: Said, url: &str, tx: &mut Tx) {
    // A run of another server is shown there.
    if let Some((server, run)) = read::workflow_run(url)
        && app.shown_server() != server
        && let Some(main) = app.main()
        && (app.workflow_servers(main).iter()).any(|(id, _)| *id == server)
    {
        app.open_there(&server, tx, |main| main.open_workflow(&run));
        return;
    }
    let held = tx.mods();
    let browser = held.cmd || held.ctrl || held.shift || held.alt;
    let Some(main) = app.main_mut() else { return };
    let followed = composer::follow(main, tx, |main| main.follow_link_of(said, url, browser));
    let opened = match followed {
        Followed::Done => true,
        Followed::Browser(url) => tx.open_url(&url).is_ok(),
        Followed::Nothing => false,
    };
    if !opened {
        main.notify(Notice::error("Unable to open link").text(url.to_string()));
    }
}

/// A press on a web address outside an answer: as one in an answer, else the system's browser.
/// Says whether something took it.
pub(crate) fn open_web(app: &mut App, url: &str, tx: &mut Tx) -> bool {
    let held = tx.mods();
    let browser = held.cmd || held.ctrl || held.shift || held.alt;
    let Some(main) = app.main_mut() else {
        return tx.open_url(url).is_ok();
    };
    match composer::follow(main, tx, |main| main.follow_link(url, browser)) {
        Followed::Done => true,
        Followed::Browser(url) => tx.open_url(&url).is_ok(),
        Followed::Nothing => false,
    }
}

/// The menu of a link, on a right press.
pub(crate) fn secondary(app: &mut App, url: &str, at: PointerPress, _: &mut Tx) {
    secondary_of(app, Said::default(), url, at);
}

fn secondary_of(app: &mut App, said: Said, url: &str, at: PointerPress) {
    if let Some(main) = app.main_mut() {
        main.open_link_menu_of(said, url, at);
    }
}

/// Keeps the wake the card's wait asks for.
fn keep(app: &mut App, tx: &mut Tx, told: impl FnOnce(&mut Main, i64) -> Option<i64>) {
    let now = app.time();
    if let Some(due) = app.main_mut().and_then(|main| told(main, now)) {
        tx.wake_at_unix_key(WAKE, due);
    }
}

/// The card of the address under the pointer, for words with a press of their own.
pub(crate) fn hover(app: &mut App, url: Option<&str>, rect: Option<[f32; 4]>, tx: &mut Tx) {
    keep(app, tx, |main, now| main.point_link(url.zip(rect), now));
}

/// The card of the link the pointer rests on, pushed into `layer`.
pub fn card(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let Some((url, rect, named)) = main.link_card() else {
        return;
    };
    let look = app.look(dark);
    let body = match named {
        Named::Thread(link) => thread(look, main, &link),
        Named::Pull(pull) => match main.pull_preview(&pull) {
            Some(Read::Ready(preview)) => {
                let subject = main.link_subject(url);
                Some(pull_body(look, preview, subject, app.now))
            }
            Some(Read::Failed) => Some(address(look, url)),
            _ => None,
        },
        Named::Issue(reference) => match main.issue_preview(&reference) {
            Some(Read::Ready(detail)) => {
                let entry = &detail.entry;
                let (sign, color) = state_sign(look, &entry.state);
                let state = state_words(look, sign, color, &entry.state.name, true);
                Some(work(
                    look,
                    &entry.scope,
                    &entry.display_key,
                    state,
                    &entry.title,
                    entry.author.as_ref(),
                    &entry.created_at,
                    app.now,
                ))
            }
            Some(Read::Failed) => Some(address(look, url)),
            _ => None,
        },
        Named::Plain(shown) => Some(address(look, &shown)),
    };
    let Some(body) = body else { return };
    HoverCard::new(CARD)
        .anchor_rect(rect)
        .open(true)
        .placement(Placement::Top)
        .width(320.0)
        .label("Link preview")
        .on_hover_tx(|app: &mut App, on: bool, tx: &mut Tx| {
            keep(app, tx, |main, now| {
                if on {
                    main.point_link_card();
                    None
                } else {
                    main.leave_link_card(now)
                }
            });
        })
        .child(crate::glance_card_view::keeps_presses(body.px(6.0).py(4.0)))
        .build_overlay(&look.kit, layer);
}

fn small(look: &Look, words: impl Into<String>) -> El {
    text(words.into()).font(TINY).color(look.muted)
}

fn address(look: &Look, url: &str) -> El {
    col().child(small(look, url).wrap_anywhere())
}

fn state_words(look: &Look, sign: &'static Icon, color: Color, label: &str, said: bool) -> El {
    let state = row()
        .gap(4.0)
        .items_center()
        .role("img")
        .label(label)
        .help(label)
        .child(icon(sign, 12.0).color(color));
    if said {
        state.child(small(look, label))
    } else {
        state
    }
}

/// The web app's `resolvePullRequestState`.
fn pull_state(look: &Look, state: &str, draft: bool) -> (&'static Icon, Color, &'static str) {
    match state {
        "merged" => (&icons::MERGE, look.project(13), "Merged"),
        "closed" => (&icons::PULL_REQUEST, look.failed, "Closed"),
        _ if draft => (&icons::PULL_REQUEST, look.muted, "Draft"),
        _ => (&icons::PULL_REQUEST, look.done, "Open"),
    }
}

/// The pull request's card. A link to a comment or a commit of it shows that in place of the
/// title and the author (`PullRequestLinkPreview`).
fn pull_body(look: &Look, one: &Preview, subject: Option<&Read<Option<Subject>>>, now: i64) -> El {
    let (sign, color, label) = pull_state(look, &one.state, one.is_draft);
    let state = state_words(look, sign, color, label, false);
    let key = format!("#{}", one.number);
    let shown = match subject {
        Some(Read::Asking) => Some(small(look, "Loading\u{2026}")),
        Some(Read::Ready(Some(Subject::Comment(said)))) => Some(comment(look, said, now)),
        Some(Read::Ready(Some(Subject::Commit(made)))) => Some(commit(look, made, now)),
        _ => None,
    };
    if let Some(shown) = shown {
        return col()
            .gap(6.0)
            .child(head(look, &one.repository, &key, state))
            .child(shown);
    }
    let author = one.author.as_ref().map(|author| Actor {
        login: author.login.clone(),
        name: author.name.clone(),
    });
    work(
        look,
        &one.repository,
        &key,
        state,
        &one.title,
        author.as_ref(),
        &one.created_at,
        now,
    )
}

fn named(login: &str) -> Actor {
    Actor {
        login: login.to_owned(),
        name: None,
    }
}

fn comment(look: &Look, said: &Comment, now: i64) -> El {
    let who = row()
        .gap(6.0)
        .items_center()
        .child(avatar(look, &named(&said.author)))
        .child(
            text(said.author.clone())
                .font(TINY)
                .color(look.text)
                .truncate(),
        );
    let who = match said.outcome {
        None => who.child(small(look, "commented")),
        Some("approved") => who.child(state_words(
            look,
            &icons::CHECK,
            look.done,
            "Approved",
            true,
        )),
        Some("dismissed") => who.child(small(look, "Dismissed")),
        Some(_) => who.child(state_words(
            look,
            &icons::WARNING,
            look.failed,
            "Changes requested",
            true,
        )),
    };
    let who = who.child(small(look, ago(&said.at, now)));
    let body = col().gap(6.0).child(who);
    match &said.excerpt {
        Some(excerpt) => body.child(
            text(excerpt.clone())
                .font(TINY)
                .color(look.text)
                .wrap()
                .max_lines(4),
        ),
        None => body,
    }
}

fn commit(look: &Look, made: &Commit, now: i64) -> El {
    let mut who = row()
        .gap(6.0)
        .items_center()
        .child(text(made.id.clone()).font(TINY.mono()).color(look.muted));
    if let Some(author) = &made.author {
        who = who
            .child(avatar(look, &named(author)))
            .child(small(look, author.clone()).truncate());
    }
    col()
        .gap(6.0)
        .child(
            text(made.headline.clone())
                .font(SMALL_MEDIUM)
                .color(look.title),
        )
        .child(who.child(small(look, ago(&made.at, now))))
}

fn head(look: &Look, scope: &str, key: &str, state: El) -> El {
    row()
        .gap(6.0)
        .items_center()
        .child(small(look, scope).truncate())
        .child(small(look, key))
        .child(state)
}

/// What the cards of a pull request and an issue share.
#[allow(clippy::too_many_arguments)]
fn work(
    look: &Look,
    scope: &str,
    key: &str,
    state: El,
    title: &str,
    author: Option<&Actor>,
    created: &str,
    now: i64,
) -> El {
    let who = author.map_or_else(
        || "ghost".to_owned(),
        |actor| match &actor.name {
            Some(name) if !name.is_empty() && *name != actor.login => {
                format!("{name} (@{})", actor.login)
            }
            _ => actor.login.clone(),
        },
    );
    let ghost = Actor {
        login: "ghost".to_owned(),
        name: None,
    };
    let opened = row()
        .gap(6.0)
        .items_center()
        .child(avatar(look, author.unwrap_or(&ghost)))
        .child(
            col()
                .min_w(0.0)
                .child(small(look, who).truncate())
                .child(small(look, format!("opened {}", ago(created, now)))),
        );
    col()
        .gap(6.0)
        .child(head(look, scope, key, state))
        .child(text(title.to_owned()).font(SMALL_MEDIUM).color(look.title))
        .child(opened)
}

fn line(look: &Look, sign: &'static Icon, words: impl Into<String>) -> El {
    signed(look, icon(sign, 12.0).color(look.muted), words)
}

fn signed(look: &Look, sign: El, words: impl Into<String>) -> El {
    row()
        .gap(8.0)
        .items_center()
        .child(sign)
        .child(text(words.into()).font(TINY).color(look.text).truncate())
}

/// The thread's title, project, branch, model and linked pull requests. A thread that is not in
/// the list only has its title.
fn thread(look: &Look, main: &Main, link: &read::ThreadLink) -> Option<El> {
    let Some((id, title, project)) = main.card_thread(link) else {
        let (words, _) = main.thread_chip(link, None);
        return Some(col().child(text(words).font(SMALL).color(look.muted)));
    };
    let row_of = main.view.shell.thread(&id);
    let project = project.and_then(|project| {
        let mut projects = main.view.shell.projects.iter();
        let one = projects.find(|one| one.id == project)?;
        Some(signed(
            look,
            icon::of(look, main, &one.id, 12.0),
            one.title.as_str(),
        ))
    });
    let branch = row_of.and_then(|row| row.branch.clone());
    // The provider's logo before the model, as `ThreadChipHoverCard` has it.
    let model = row_of.map(|row| {
        let known = main.view.catalog.model(&row.selection);
        let words = known.map_or_else(|| row.model.clone(), |model| model.short.clone());
        let driver = agent_sign::driver(main, &row.provider);
        let sign = agent_sign::of_agent(look, main, Some(&row.provider), driver, 12.0);
        (sign, words)
    });
    let pulls = row_of.map(|row| {
        let linked = row
            .pulls
            .iter()
            .filter(|one| one.source != "stack-dismissed");
        linked
            .map(|one| {
                let title = one.snapshot.as_ref().map(|s| s.title.clone());
                format!("#{} {}", one.number, title.unwrap_or_default())
            })
            .collect::<Vec<_>>()
    });
    Some(
        col()
            .gap(6.0)
            .child(text(title).font(SMALL_MEDIUM).color(look.title).truncate())
            .children(project)
            .children(branch.map(|words| line(look, &icons::BRANCH, words)))
            .children(
                model
                    .filter(|(_, words)| !words.is_empty())
                    .map(|(sign, words)| signed(look, sign, words)),
            )
            .children(pulls.filter(|pulls| !pulls.is_empty()).map(|pulls| {
                col().pt(6.0).gap(4.0).children(
                    pulls
                        .into_iter()
                        .map(|words| line(look, &icons::PULL_REQUEST, words)),
                )
            })),
    )
}
