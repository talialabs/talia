//! The header of a pull request's page (`PullRequestDetailCrumbs` and the fold under it): where it
//! is on the host, who wrote it and when, its branches, the threads it is linked from, and the
//! short line that stays once the header is scrolled away.

use rune::{Align, El, Icon, ScrollPos, Side, Tx, col, el, icon, row, text};
use rune_kit::{Menu, MenuItem};
use talia_native_client::commits::pulls::{Detail, method_words};
use talia_native_client::thread_pulls::url;
use talia_native_client::{issues, pull_ask, pull_branch, pull_head, pull_review, pullwork};
use talia_native_parts::button::{Button, IconButton, Size, Variant};
use talia_native_parts::values;

use crate::app::commits::pulls::Page;
use crate::app::notices::Notice;
use crate::app::pages::Page as Pages;
use crate::app::pull_ask::Ask;
use crate::app::pull_code::Tab;
use crate::app::pull_head::{Approval, Findings, Threads};
use crate::app::pull_machines::PullMachine;
use crate::app::pullwork::At;
use crate::app::{App, Main};
use crate::floats::Floats as _;
use crate::git_actions::pull::{colour, quiet, web};
use crate::keys;
use crate::look::{Look, SMALL_MEDIUM, TINY, TINY_MEDIUM};
use crate::opened::opened;
use crate::small_menu_view::pull_number;
use crate::{glance_view, icons, pane_view};

/// How tall the header is at least once the page is scrolled: more where its buttons need a line.
const SHORT: f32 = 66.0;
const THREADS: &str = "pull-threads-menu";
const MORE: &str = "pull-more-menu";
const CHECKOUT: &str = "pull-checkout-menu";
/// What the person's approval does not do.
const ADVISORY: &str = "Without write access, your approval is visible but doesn't count toward \
                        required reviews.";

fn act(app: &mut App, change: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        change(main);
    }
}

fn does(change: impl Fn(&mut Main) + 'static) -> impl Fn(&mut App) + 'static {
    move |app: &mut App| act(app, &change)
}

/// Opens an address the host sent.
pub(crate) fn open(url: String) -> impl Fn(&mut App, &mut Tx) + 'static {
    move |app: &mut App, tx: &mut Tx| {
        if !(web(&url) && tx.open_url(&url).is_ok())
            && let Some(main) = app.main_mut()
        {
            main.notify(Notice::error("Unable to open link").text(url.clone()));
        }
    }
}

/// [`open`] for an item of the menu, which goes.
fn leave(url: String) -> impl Fn(&mut App, &mut Tx) {
    let open = open(url);
    move |app: &mut App, tx: &mut Tx| {
        act(app, |main| main.show_pull_more(false));
        open(app, tx);
    }
}

/// An item of the menu that copies `what`, and says so.
fn copies(what: String, said: &'static str) -> impl Fn(&mut App, &mut Tx) {
    move |app: &mut App, tx: &mut Tx| {
        tx.copy(what.clone());
        act(app, |main| {
            main.show_pull_more(false);
            main.notify(Notice::success(said));
        });
    }
}

/// A press on words that leads to the host.
fn link(look: &Look, key: &str, name: String, inside: Vec<El>, url: String) -> El {
    row()
        .key(key.to_owned())
        .role("link")
        .focusable(true)
        .label(name)
        .min_w(0.0)
        .h(20.0)
        .px(3.0)
        .gap(4.0)
        .radius(5.0)
        .items_center()
        .hover_fill(look.hover)
        .on_press(open(url))
        .children(inside)
}

/// The number, which opens it on the host.
fn number(look: &Look, main: &Main, detail: &Detail) -> Option<El> {
    let number = main.shown_pull()?.number;
    let state = colour(look, Some(detail.state.as_str()));
    let term = pull_review::term(&detail.provider);
    let words = link(
        look,
        "pull-number",
        format!("Open {term} #{number} on host"),
        vec![
            text(format!("#{number}")).font(TINY_MEDIUM).color(state),
            icon(&icons::EXTERNAL, 12.0).color(state),
        ],
        detail.url.clone(),
    );
    Some(pull_number(words, number, &detail.url, &detail.provider))
}

fn private(look: &Look) -> El {
    row()
        .key("pull-private")
        .label("Private")
        .h(18.0)
        .px(6.0)
        .gap(4.0)
        .radius(values::BADGE)
        .border(1.0, look.line)
        .items_center()
        .child(icon(&icons::LOCK, 11.0).color(look.muted))
        .child(text("Private").font(TINY).color(look.muted))
}

/// What the first line of the header says beside the number.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Row {
    /// The repository; the title is under it.
    Place,
    Title,
    /// The title and what comes next: nothing else says it.
    Alone,
}

/// Where it is, and at the end what can be done with it on every tab
/// (`PullRequestDetailCrumbs`).
fn first(app: &App, look: &Look, main: &Main, (page, detail): (&Page, &Detail), says: Row) -> El {
    let state = colour(look, Some(detail.state.as_str()));
    let line = row()
        .key("pull-crumbs")
        .min_h(28.0)
        .gap(8.0)
        .items_center()
        // The buttons go under what it says where there is no room beside it.
        .flex_wrap()
        .child(icon(&icons::PULL_REQUEST, 14.0).color(state));
    let line = if says != Row::Place {
        line.children(number(look, main, detail)).child(
            row().grow(1.0).min_w(140.0).child(
                text(detail.title.clone())
                    .font(SMALL_MEDIUM)
                    .color(look.title)
                    .truncate()
                    .min_w(0.0),
            ),
        )
    } else {
        let repository = text(detail.repository.clone())
            .font(TINY)
            .color(look.muted)
            .truncate()
            .min_w(0.0);
        let repository = match pull_head::repository_url(&detail.url) {
            Some(url) => link(
                look,
                "pull-repository",
                format!("Open {} repository", detail.repository),
                vec![repository],
                url.to_owned(),
            ),
            None => row().key("pull-repository").min_w(0.0).child(repository),
        };
        let private =
            (detail.visibility.as_deref() == Some("private")).then(|| private(look));
        line.child(
            row()
                .key("pull-place")
                .grow(1.0)
                .flex_basis(0.0)
                .min_w(240.0)
                .gap(8.0)
                .items_center()
                .child(text(detail.state_words()).font(TINY_MEDIUM).color(state))
                .child(repository.shrink())
                .children(number(look, main, detail))
                .children(private),
        )
    };
    let next = (says == Row::Alone).then(|| next(look, main, page, detail));
    let acts = row()
        .key("pull-does")
        .max_w_full()
        .flex_wrap()
        .gap(6.0)
        .items_center()
        .children(next.into_iter().flatten())
        .children(
            main.pull_threads_linked()
                .map(|threads| linked(look, main, threads)),
        )
        .child(
            IconButton::new(&icons::RESET, "Refresh")
                .icon_size(14.0)
                .build(look.paint())
                .key("pull-refresh")
                // What the Code tab shows is read again with it.
                .on_press(does(Main::refresh_pull_code))
                .press_on_return(),
        )
        .children(check_out(app, look, main))
        .child(more_button(look, main, detail));
    line.child(acts)
}

/// What comes next, beside where it stands: a review of one's own, and the one thing its state
/// calls for.
fn next(look: &Look, main: &Main, page: &Page, detail: &Detail) -> Vec<El> {
    let primary = crate::git_actions::pull::primary(look, main, page, detail);
    let approval = approval(look, main, detail, primary.is_empty());
    approval.into_iter().chain(primary).collect()
}

/// Where it stands, in one sentence, and what comes next (`PullRequestDetailStateLine`).
fn state(look: &Look, main: &Main, page: &Page, detail: &Detail) -> Option<El> {
    let (sentence, failing) = main.pull_sentence()?;
    let failing = failing.then(|| icon(&icons::FAILED, 14.0).color(look.failed));
    let next = next(look, main, page, detail);
    let next = (!next.is_empty()).then(|| {
        row()
            .key("pull-next")
            .gap(6.0)
            .items_center()
            .flex_wrap()
            .children(next)
    });
    let line = row()
        .key("pull-state-line")
        .min_h(42.0)
        .pl(12.0)
        .pr(8.0)
        .py(7.0)
        .gap(8.0)
        .radius(11.0)
        .fill(look.hover)
        .items_center()
        .flex_wrap()
        .child(
            row()
                .key("pull-sentence")
                .label(sentence.clone())
                .gap(8.0)
                .items_center()
                .grow(1.0)
                .flex_basis(0.0)
                .min_w(180.0)
                .children(failing)
                .child(
                    text(sentence)
                        .font(SMALL_MEDIUM)
                        .color(look.title)
                        .wrap()
                        .shrink()
                        .min_w(0.0),
                ),
        )
        .children(next);
    let said = said(look, main, page, detail);
    Some(col().key("pull-stands").gap(6.0).child(line).children(said))
}

/// What the button for what comes next asks, or why there is none.
fn said(look: &Look, main: &Main, page: &Page, detail: &Detail) -> Option<El> {
    let words = match crate::pull_branch_view::auto_merge(main, page, detail) {
        Ok(auto) => auto.filter(|auto| auto.first).and_then(|auto| auto.said),
        Err(why) => Some(why.to_owned()),
    };
    words.map(|words| crate::pull_branch_view::said_beside(look, "pull-auto-question", words))
}

/// "Check out", on the page of all pull requests: beside a thread the thread has its own folder.
fn check_out(app: &App, look: &Look, main: &Main) -> Option<El> {
    if main.page() != Some(Pages::Pulls) {
        return None;
    }
    let page = main.pull_key()?;
    let busy = app
        .pull_acting(main, &page, &app.pull_machines(main))
        .pull_preparing();
    let words = if busy { "Checking out..." } else { "Check out" };
    let button = Button::new(words)
        .variant(Variant::Outline)
        .size(Size::Compact)
        .icon(&icons::BRANCH)
        .trailing(&icons::CHEVRON_DOWN)
        .icon_size(13.0)
        .on(main.pull_checkout_open())
        .build(look.paint())
        .key("pull-checkout");
    Some(
        Menu::new(pane_view::way_back(main, CHECKOUT))
            .trigger(button)
            .open(main.pull_checkout_open())
            .on_toggle(|app: &mut App| {
                act(app, |main| {
                    let open = !main.pull_checkout_open();
                    main.show_pull_checkout(open);
                });
            })
            .build_trigger(&look.kit),
    )
}

/// Where it can be checked out, and on which machine.
fn checkouts(app: &App, main: &Main) -> Option<Menu> {
    let page = main.pull_key()?;
    let machines = app.pull_machines(main);
    let acting = app.pull_acting(main, &page, &machines);
    let busy = acting.pull_preparing();
    // One in a worktree also starts work in a folder of its own.
    let worktree = acting.pull_may_write() && acting.pull_may_operate();
    let checks_out = |worktree: bool| {
        let page = page.clone();
        pick(move |main| main.check_out_pull_here(&page, worktree))
    };
    let menu = Menu::new(pane_view::way_back(main, CHECKOUT))
        .label("Check out")
        .open(true)
        .on_close(|app: &mut App| act(app, |main| main.show_pull_checkout(false)))
        .item(
            item(
                "pull-checkout-worktree",
                "In a separate worktree",
                &icons::BRANCH_PLUS,
                "Its own folder and thread. Nothing you have open moves.",
            )
            .aria_disabled(busy || !worktree)
            .on_select_tx(checks_out(true)),
        )
        .item(
            item(
                "pull-checkout-local",
                "In this repository",
                &icons::BRANCH,
                "Switches the branch you are working in.",
            )
            .aria_disabled(busy || !acting.pull_may_write())
            .on_select_tx(checks_out(false)),
        );
    Some(on_machines(menu, main, &page, machines, busy))
}

/// The machines that have the repository: what goes to a thread goes to the chosen one.
fn on_machines(
    mut menu: Menu,
    main: &Main,
    page: &str,
    machines: Vec<PullMachine>,
    busy: bool,
) -> Menu {
    if machines.is_empty() {
        return menu;
    }
    let elsewhere = main
        .pull_chosen(page)
        .and_then(|chosen| machines.iter().find(|one| one.environment == chosen));
    let checked = elsewhere
        .or_else(|| machines.first())
        .map(|one| one.environment.clone());
    menu = menu.separator();
    for machine in machines {
        let on = checked.as_deref() == Some(machine.environment.as_str());
        let page = page.to_owned();
        let environment = machine.environment.clone();
        menu = menu.item(
            MenuItem::new(machine.label)
                .key(format!("pull-machine:{}", machine.environment))
                .icon(glance_view::machine_sign(machine.kind))
                .radio(on)
                .close_on_select(false)
                .aria_disabled(busy)
                .on_select(move |app: &mut App| app.choose_pull_machine(&page, &environment)),
        );
    }
    menu
}

const FINISH: &str = "pull-finish-review";

/// The review, opened at "Finish review" with its field ready. Mounted at the window's root, as
/// the lists of the page are.
pub(crate) fn review(look: &Look, main: &Main) -> Option<El> {
    if !main.pull_review_at_button() {
        return None;
    }
    let detail = main.pull_page()?.detail.as_ref()?;
    let composer = crate::pull_talk_view::composer(look, main, detail)?;
    let term = if detail.provider == "gitlab" {
        "Review merge request"
    } else {
        "Review pull request"
    };
    let close = |app: &mut App| act(app, Main::close_pull_review);
    let title = row()
        .key("pull-review-title")
        .items_center()
        .child(text(term).font(SMALL_MEDIUM).color(look.title))
        .child(el().grow(1.0))
        .child(
            row()
                .key("pull-review-close")
                .role("button")
                .focusable(true)
                .label("Close composer")
                .size(22.0, 22.0)
                .radius(6.0)
                .center()
                .hover_fill(look.hover)
                .on_press(close)
                .child(icon(&icons::CLOSE, 12.0).color(look.muted)),
        );
    let shown = col()
        .key("pull-review-popover")
        .surface("dialog")
        .label(term)
        .w(420.0)
        .max_w_full()
        .padding(10.0)
        .gap(8.0)
        .radius(12.0)
        .fill(look.raised)
        .border(1.0, look.edge)
        .box_shadow(look.raised_shadow)
        .modal(true, close)
        .focus_return(pane_view::way_back(main, FINISH))
        // Gone by another way (another page, another tab): it does not come back by itself.
        .on_unmount(move |app: &mut App, _: &mut Tx| close(app))
        .child(title)
        .child(composer)
        .anchored_fit(
            pane_view::way_back(main, FINISH),
            Side::Bottom,
            Align::End,
            6.0,
        );
    Some(opened(shown, crate::pull_talk_view::DRAFT))
}

/// "Approve", on a second press.
fn approval(look: &Look, main: &Main, detail: &Detail, alone: bool) -> Option<El> {
    let offered = main.pull_approval()?;
    let page = main.pull_key()?;
    // The button stays while what hangs on it is open, whatever is rubbed out there.
    let open = main.pull_review_at_button();
    let offered = if open { Approval::Finish } else { offered };
    let advisory = detail.viewer_permissions.approval_advisory == Some(true);
    let variant = if alone && !advisory {
        Variant::Default
    } else {
        Variant::Secondary
    };
    let helped = |button: Button| {
        if advisory {
            button.help(ADVISORY)
        } else {
            button
        }
    };
    if offered == Approval::Approved {
        let badge = row()
            .key("pull-approved")
            .role("img")
            .label("You approved")
            .h(24.0)
            .px(8.0)
            .gap(5.0)
            .radius(7.0)
            .border(1.0, look.line)
            .items_center()
            .child(icon(&icons::CHECK, 12.0).color(look.done))
            .child(text("You approved").font(TINY_MEDIUM).color(look.text));
        return Some(if advisory {
            badge.help(ADVISORY)
        } else {
            badge
        });
    }
    if offered == Approval::Finish {
        let finish = Button::new("Finish review").variant(variant).size(Size::Xs);
        let finish = helped(finish)
            .build(look.paint())
            .on_press(|app: &mut App| act(app, Main::open_pull_review))
            .key(FINISH)
            .expanded(open);
        return Some(pane_view::opens(main, FINISH, finish));
    }
    let armed = offered == Approval::Offered { armed: true };
    let words = match offered {
        Approval::Sending => "Approving...",
        _ if armed => "Confirm approve?",
        _ => "Approve",
    };
    let head = main.pull_page()?.seen_head().map(str::to_owned);
    // The question is that of one page of one server: the same button of a page beside it is
    // elsewhere too, and leaves that page's own question.
    let (pane, own) = (main.keyboard_pane(), page.clone());
    let button = Button::new(words)
        .variant(variant)
        .size(Size::Xs)
        .disabled(matches!(offered, Approval::Sending | Approval::Unsure));
    let button = helped(button)
        .build(look.paint())
        .on_press(keys::confirms(
            Main::approval_asked,
            move |app: &mut App, _: &mut Tx| {
                let now = app.time();
                act(app, |main| main.approve_pull(&page, head.as_deref(), now));
            },
        ))
        // As wide either way, so that the confirming press lands on it.
        .min_w(140.0)
        .key("pull-head-approve")
        // The question ends with a press anywhere else.
        .on_any_press(move |app: &mut App, _, at, _| {
            if (at.x < 0.0 || at.y < 0.0 || at.x > at.w || at.y > at.h)
                && let Some(main) = app.main_with_mut(pane)
            {
                main.disarm_pull_approval_of(&own);
            }
        });
    Some(button)
}

fn more_button(look: &Look, main: &Main, detail: &Detail) -> El {
    let name = format!("More {} actions", pull_review::term(&detail.provider));
    let button = IconButton::new(&icons::DOTS, name)
        .icon_size(15.0)
        .on(main.pull_more_open())
        .build(look.paint())
        .key("pull-more-actions");
    Menu::new(pane_view::way_back(main, MORE))
        .trigger(button)
        .open(main.pull_more_open())
        .on_toggle(|app: &mut App| {
            act(app, |main| {
                let open = !main.pull_more_open();
                main.show_pull_more(open);
                if open {
                    // What the guide's line says is read, whichever tab is shown.
                    main.load_pull_guide_menu();
                }
            });
        })
        .build_trigger(&look.kit)
}

/// A press on an item of the menu: the menu goes, and what it says is done, on the chosen machine
/// where that is another one.
fn pick(change: impl Fn(&mut Main) + 'static) -> impl Fn(&mut App, &mut Tx) + 'static {
    move |app: &mut App, tx: &mut Tx| {
        act(app, |main| {
            main.show_pull_more(false);
            main.show_pull_checkout(false);
            change(main);
        });
        app.hand_over(tx);
    }
}

/// An item of the menu with a line under its words.
fn item(key: &str, words: impl Into<String>, symbol: &'static Icon, line: &str) -> MenuItem {
    let item = MenuItem::new(words.into()).key(key.to_owned()).icon(symbol);
    if line.is_empty() {
        item
    } else {
        item.description(line.to_owned()).wrap(true)
    }
}

/// The item that links the pull request to a thread or takes it from the one it stands beside
/// (`PullRequestThreadLinks`).
fn linking(main: &Main, address: &str) -> Option<MenuItem> {
    // Beside a thread that the server has, the item is about that thread.
    let beside = main.hands_off() && main.links_pulls();
    let address = address.to_owned();
    if let Some(which) = main.linked_as(&address).filter(|_| beside) {
        let item = item(
            "pull-unlink-thread",
            "Unlink from this thread",
            &icons::UNLINK,
            "",
        );
        return Some(item.on_select_tx(pick(move |main| main.unlink_pull(&which))));
    }
    url::parse(&address)?;
    let words = if beside {
        "Link to this thread"
    } else {
        "Link to thread"
    };
    let item = item("pull-link-thread", words, &icons::LINK, "");
    Some(item.on_select_tx(pick(move |main| {
        if beside {
            main.link_pull_at(&address);
        } else {
            main.pick_pull_thread(&address);
        }
    })))
}

/// What the menu offers of merging, where it is not what comes next.
fn merges(main: &Main, detail: &Detail) -> Vec<MenuItem> {
    let Some(page) = main.pull_page() else {
        return Vec::new();
    };
    // A draft in conflict has "Resolve conflicts" beside where it stands.
    let ready = (pullwork::conflicting(detail)
        && pullwork::may_mark_ready(detail)
        && main.pull_may_write())
    .then(|| {
        item(
            "pull-menu-ready",
            "Ready for review",
            &icons::PULL_REQUEST,
            "",
        )
        .aria_disabled(main.marking_ready(At::Page))
        .on_select_tx(pick(|main| main.mark_ready(At::Page)))
    });
    let merge = crate::git_actions::pull::merge_item(main, page, detail);
    // The way it would be merged is chosen beside the button; there is none here.
    let chosen = main.merge_method();
    let ways: Vec<&str> = if detail.waiting_words().is_some() && merge.is_some() {
        detail.merge_methods()
    } else {
        Vec::new()
    };
    let ways = ways.iter().filter(|_| ways.len() > 1).map(|way| {
        let method = (*way).to_owned();
        MenuItem::new(method_words(way))
            .key(format!("pull-way:{way}"))
            .radio(chosen.as_deref() == Some(*way))
            .close_on_select(false)
            .on_select(does(move |main| main.choose_merge_method(&method)))
    });
    let auto = crate::pull_branch_view::auto_merge(main, page, detail);
    let auto = auto.ok().flatten().filter(|auto| !auto.first);
    let auto = auto.as_ref().map(crate::pull_branch_view::auto_item);
    { ready.into_iter().chain(merge).chain(auto) }
        .chain(ways)
        .collect()
}

/// The menu of more actions (`PullRequestActionsMenu`).
fn more(app: &App, main: &Main) -> Option<Menu> {
    let page = main.pull_key()?;
    let detail = main.pull_page()?.detail.as_ref()?;
    let (short, term) = pull_ask::terms(&detail.url);
    let here = main.hands_off();
    // With the repository on more than one machine, what goes to a thread goes by the chosen
    // one: whether it is busy and what this session may do there.
    let machines = app.pull_machines(main);
    let acting = app.pull_acting(main, &page, &machines);
    let busy = acting.pull_preparing();
    let adds = if here {
        format!("Adds the {term} to this thread's composer.")
    } else {
        format!("Opens a thread that knows which {term} you mean.")
    };
    let asks = |ask: Ask| {
        let page = page.clone();
        pick(move |main| main.ask_about_pull(&page, ask))
    };
    let mut menu = Menu::new(pane_view::way_back(main, MORE))
        .label("More actions")
        .open(true)
        .on_close(|app: &mut App| act(app, |main| main.show_pull_more(false)));
    if let Some(linking) = linking(main, &detail.url) {
        menu = menu.item(linking);
    }
    menu = menu
        .item(
            item(
                "pull-ask-question",
                "Ask a question",
                &icons::QUESTION,
                &adds,
            )
            .aria_disabled(busy)
            .on_select_tx(asks(Ask::Question)),
        )
        .item(
            item(
                "pull-explain",
                format!("Explain this {short}"),
                &icons::LIGHTBULB,
                "A walk through the diff and what to read closely.",
            )
            .aria_disabled(busy)
            .on_select_tx(asks(Ask::Explain)),
        );
    // A checkout writes to the repository, one in a worktree also starts work in a folder of its own.
    let worktree = acting.pull_may_write() && acting.pull_may_operate();
    if let Some(findings) = main.pull_findings() {
        let words = if here {
            "Fix findings in this thread"
        } else {
            "Fix findings in a thread"
        };
        let line = match findings {
            _ if busy => "Preparing...",
            Findings::Ready => "",
            Findings::Reading => "Reading the conversation...",
            Findings::Unread => "Could not load pull request activity",
        };
        let page = page.clone();
        menu = menu.item(
            item("pull-fix-findings", words, &icons::HAMMER, line)
                .aria_disabled(busy || findings != Findings::Ready || !(here || worktree))
                .on_select_tx(pick(move |main| main.fix_pull_findings(&page))),
        );
    }
    let guide = main.pull_guide_menu();
    if let Some((words, running)) = guide {
        let page = page.clone();
        menu = menu.item(
            MenuItem::new(words)
                .key("pull-write-guide")
                .icon(&icons::SCROLL_TEXT)
                .aria_disabled(running)
                .on_select_tx(pick(move |main| main.choose_pull_guide_menu(&page))),
        );
    }
    menu = on_machines(menu, main, &page, machines, busy);
    menu = menu.separator();
    if let Some((on, saving)) = main.pull_maintainer_edits() {
        let words = if saving {
            "Saving…"
        } else {
            "Maintainers can push to this branch. If your fork has workflows, this can also \
             give access to its secrets."
        };
        let page = page.clone();
        menu = menu
            .item(
                MenuItem::new("Allow edits from maintainers")
                    .key("pull-maintainer-edits")
                    .checked(on)
                    .description(words)
                    .wrap(true)
                    .close_on_select(false)
                    .aria_disabled(saving || !main.pull_may_write())
                    .on_select(does(move |main| main.switch_maintainer_edits(&page, !on))),
            )
            .separator();
    }
    let merging = merges(main, detail);
    if !merging.is_empty() {
        for item in merging {
            menu = menu.item(item);
        }
        menu = menu.separator();
    }
    let number = main.shown_pull()?.number;
    menu = menu.item(
        item("pull-copy-number", "Copy number", &icons::COPY, "")
            .on_select_tx(copies(format!("#{number}"), "Number copied")),
    );
    if let Some(command) = pull_branch::checkout_command(detail, number) {
        menu = menu.item(
            item(
                "pull-copy-checkout",
                "Copy checkout command",
                &icons::TERMINAL,
                "",
            )
            .on_select_tx(copies(command, "Checkout command copied")),
        );
    }
    let host = issues::provider_name(&detail.provider);
    menu = menu.item(
        item(
            "pull-open-host",
            format!("Open on {host}"),
            &icons::ARROW_UP_RIGHT,
            "",
        )
        .on_select_tx(leave(detail.url.clone())),
    );
    if let Some(repository) = pull_head::repository_url(&detail.url) {
        let words = format!("Open {}", detail.repository);
        menu = menu.item(
            item("pull-open-repository", words, &icons::FOLDER, "")
                .on_select_tx(leave(repository.to_owned())),
        );
    }
    Some(menu)
}

/// How many threads it is linked from; a press lists them.
fn linked(look: &Look, main: &Main, linked: Threads) -> El {
    let count = linked.threads.len();
    let name = match count {
        0 => "Linked threads".to_owned(),
        1 => "Linked from 1 thread".to_owned(),
        count => format!("Linked from {count} threads"),
    };
    let shown = if count == 0 {
        "?".to_owned()
    } else {
        count.to_string()
    };
    let trigger = row()
        .key("pull-threads")
        .role("button")
        .focusable(true)
        .label(name.clone())
        .h(26.0)
        .px(8.0)
        .gap(5.0)
        .radius(7.0)
        .items_center()
        .hover_fill(look.hover)
        .child(icon(&icons::MESSAGE_SQUARE, 14.0).color(look.muted))
        .child(text(shown).font(TINY_MEDIUM).color(look.muted));
    // Nothing to list: the press asks again.
    if count == 0 {
        let page = linked.page;
        return trigger.on_press(move |app: &mut App| {
            act(app, |main| main.press_pull_threads(&page));
        });
    }
    let page = linked.page;
    Menu::new(pane_view::way_back(main, THREADS))
        .trigger(trigger)
        .open(linked.listing)
        .on_toggle(move |app: &mut App| act(app, |main| main.press_pull_threads(&page)))
        .build_trigger(&look.kit)
}

/// The list under the count of linked threads.
fn threads(main: &Main, linked: Threads) -> Menu {
    let mut menu = Menu::new(pane_view::way_back(main, THREADS))
        .label("Linked threads")
        .open(linked.listing)
        .on_close(|app: &mut App| act(app, Main::close_pull_threads));
    for (id, title) in linked.threads {
        menu = menu.item(
            MenuItem::new(title)
                .key(format!("pull-linked:{id}"))
                .on_select(move |app: &mut App| {
                    act(app, |main| {
                        main.close_pull_threads();
                        main.open_thread(&id);
                    });
                }),
        );
    }
    menu
}

/// What the header's lists open, drawn above everything.
pub(crate) fn menus(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let kit = &app.look(dark).kit;
    if let Some(linked) = main.pull_threads_linked().filter(|one| one.listing) {
        threads(main, linked).build_overlay(kit, layer);
    }
    if let Some(menu) = checkouts(app, main).filter(|_| main.pull_checkout_open()) {
        menu.build_overlay(kit, layer);
    }
    if let Some(menu) = more(app, main).filter(|_| main.pull_more_open()) {
        menu.build_overlay(kit, layer);
    }
}

fn author(detail: &Detail) -> String {
    detail
        .author
        .as_ref()
        .map_or_else(|| "ghost".to_owned(), |author| author.login.clone())
}

/// When it was last changed, as a time ago; nothing where the host does not say.
fn age(app: &App, detail: &Detail) -> Option<String> {
    let at = detail.updated_at.as_deref()?;
    Some(issues::ago(at, app.now)).filter(|age| !age.is_empty())
}

/// "base ← head", with the head copied by a press.
fn branches(look: &Look, key: &str, detail: &Detail) -> Vec<El> {
    let head = detail.head_branch.clone();
    let copied = head.clone();
    vec![
        text(detail.base_branch.clone())
            .font(TINY)
            .color(look.muted)
            .truncate()
            .min_w(0.0),
        text("←").font(TINY).color(look.faint),
        row()
            .key(key.to_owned())
            .role("button")
            .focusable(true)
            .label(format!(
                "Copy {} branch: {head}",
                pull_review::term(&detail.provider)
            ))
            .min_w(0.0)
            .h(18.0)
            .px(6.0)
            .radius(5.0)
            .items_center()
            .hover_fill(look.hover)
            .on_press(move |app: &mut App, tx: &mut Tx| {
                tx.copy(copied.clone());
                act(app, |main| {
                    main.notify(Notice::success("Branch name copied"));
                });
            })
            .child(text(head).font(TINY).color(look.muted).truncate()),
    ]
}

/// The header of the page, on every tab. `tab`: the one that is shown, whose scrolling makes it
/// short.
pub(crate) fn head(app: &App, look: &Look, main: &Main, tab: Tab) -> Option<El> {
    let page = main.pull_page()?;
    let detail = page.detail.as_ref()?;
    if tab == Tab::Code {
        return Some(dense(app, look, main, page, detail));
    }
    if main.pull_head_folded(tab) {
        return Some(short(app, look, main, page, detail));
    }
    let files = if detail.changed_files == 1 {
        "1 file".to_owned()
    } else {
        format!("{} files", detail.changed_files)
    };
    let by = row()
        .key("pull-by")
        .gap(6.0)
        .items_center()
        .flex_wrap()
        .child(text(author(detail)).font(TINY).color(look.muted))
        .children(age(app, detail).map(|age| {
            text(format!("· {age} ·"))
                .font(TINY)
                .color(look.faint)
                .key("pull-age")
        }))
        .children(branches(look, "pull-head-branch", detail))
        .child(quiet(
            look,
            format!("+{} −{} · {files}", detail.additions, detail.deletions),
        ));
    let (pane, key) = (main.pane(), main.pull_key().unwrap_or_default());
    Some(
        col()
            .key("pull-head")
            .w_full()
            .px(20.0)
            .pt(10.0)
            .pb(12.0)
            .gap(8.0)
            .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
            .child(first(app, look, main, (page, detail), Row::Place))
            .child(crate::pull_edit_view::title(look, main, detail))
            .child(by)
            .children(state(look, main, page, detail))
            .on_layout_tx(move |app: &mut App, rect: [f32; 4], tx: &mut Tx| {
                pane_view::act_in(app, pane, |app| {
                    act(app, |main| main.note_pull_head(&key, rect[3]));
                });
                tx.live_only();
            }),
    )
}

/// Over the diff, which needs the room and does not say how far it is scrolled: its title and
/// where it stands.
fn dense(app: &App, look: &Look, main: &Main, page: &Page, detail: &Detail) -> El {
    col()
        .key("pull-dense")
        .w_full()
        .px(12.0)
        .py(8.0)
        .gap(6.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
        .child(first(app, look, main, (page, detail), Row::Title))
        .children(state(look, main, page, detail))
}

/// What stays of the header once the page is scrolled.
fn short(app: &App, look: &Look, main: &Main, page: &Page, detail: &Detail) -> El {
    let (pane, key) = (main.pane(), main.pull_key().unwrap_or_default());
    col()
        .key("pull-short")
        .label(format!("{}, by {}", detail.title, author(detail)))
        .w_full()
        .min_h(SHORT)
        .px(20.0)
        .py(6.0)
        .gap(2.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
        .child(first(app, look, main, (page, detail), Row::Alone))
        .child(
            row()
                .key("pull-short-branches")
                .gap(6.0)
                .min_w(0.0)
                .items_center()
                .child(text(author(detail)).font(TINY).color(look.muted))
                .children(
                    age(app, detail)
                        .map(|age| text(format!("· {age} ·")).font(TINY).color(look.faint)),
                )
                .children(branches(look, "pull-short-branch", detail)),
        )
        .children(said(look, main, page, detail))
        .on_layout_tx(move |app: &mut App, rect: [f32; 4], tx: &mut Tx| {
            pane_view::act_in(app, pane, |app| {
                let Some(main) = app.main_mut() else { return };
                match main.note_short_pull_head(&key, rect[3]) {
                    Some((path, down)) => tx.scroll_to_y(path, down),
                    None => tx.live_only(),
                }
            });
        })
}

/// The path of what a tab scrolls: a page in another pane has one of the same key.
pub(crate) fn scrolled(main: &Main, key: &str) -> String {
    format!("pull-scrolls:{}/{key}", main.place())
}

/// What a tab scrolls, by its key: its scrolling makes the header short, and whole again at its
/// top. What is read stays where it is meanwhile.
pub(crate) fn folds(main: &Main, tab: Tab, key: &'static str, scroller: El) -> El {
    let pane = main.pane();
    let page = main.pull_key().unwrap_or_default();
    let path = scrolled(main, key);
    let scroller =
        scroller.on_scroll_offset_state(move |app: &mut App, at: ScrollPos, tx: &mut Tx| {
            // The walk that gives handlers their pane does not reach this one.
            pane_view::act_in(app, pane, |app| {
                let Some(main) = app.main_mut() else { return };
                if tab == Tab::Timeline {
                    // The header is as it was left, so that the rows are too.
                    if main.pull_timeline_returns(&page, at.offset[1], at.max[1]) {
                        return tx.live_only();
                    }
                    main.note_pull_timeline_scroll(at.offset[1]);
                }
                match main.fold_pull_head(&page, tab, at.offset[1], &path, SHORT) {
                    Some(moved) if moved > 0.0 => {
                        tx.scroll_to_y(path.clone(), at.offset[1] - moved)
                    }
                    Some(_) => {}
                    None => tx.live_only(),
                }
            });
        });
    col()
        .key(format!("pull-scrolls:{}", main.place()))
        .grow(1.0)
        .min_h(0.0)
        .child(scroller)
}
