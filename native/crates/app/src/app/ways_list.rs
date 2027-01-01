//! The list of the ways to a saved server, in the settings: which there are, the one in use, their
//! order, and taking one away (`EnvironmentRoutesList.tsx`, and `removeRoute` and `reorderRoutes`
//! in upstream's `connection/registry.ts`). Upstream offers no removal of the last one, as the
//! server would go with it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rune::Tx;
use talia_native_client::connect::over_connect;
use talia_native_client::routes::{self, Found, Kind, same_address};
use talia_native_client::ssh::over_ssh;
use talia_native_client::{Action, Machine, View};

use super::notices::Notice;
use super::server_ways::Unused;
use super::settings::Page;
use super::unwritten::Change;
use super::{App, Main, machines};

/// What is done with the ways, by the environment id of their server.
#[derive(Default)]
pub struct State {
    /// The servers whose ways are listed.
    open: HashSet<String>,
    /// The way whose removal waits to be confirmed.
    removing: Option<(String, String)>,
    /// The order that a drag gives them until it is let go.
    dragged: Option<(String, Vec<String>)>,
    /// The newest order that is on its way to the file, and how many are.
    wished: HashMap<String, (Vec<String>, u32)>,
    /// The servers of which the store was asked whether the person knows of an address that is not
    /// encrypted.
    told: HashSet<String>,
}

impl State {
    /// True the first time.
    pub(super) fn tell_once(&mut self, environment_id: &str) -> bool {
        self.told.insert(environment_id.to_owned())
    }

    /// The ways to this server are listed.
    pub(super) fn list(&mut self, environment_id: &str) {
        self.open.insert(environment_id.to_owned());
    }

    pub(super) fn forget(&mut self, environment_id: &str) {
        self.open.remove(environment_id);
        self.told.remove(environment_id);
        self.removing.take_if(|(of, _)| of == environment_id);
        self.dragged.take_if(|(of, _)| of == environment_id);
    }
}

impl machines::State {
    /// What was read may be older than the last press, which the file gets soon.
    pub(super) fn keep_wished_order(&mut self) {
        for (id, (wished, _)) in &self.routes.wished {
            if let Some(ways) = self.ways.get_mut(id)
                && ways.len() == wished.len()
                && ways.iter().all(|way| wished.contains(way))
            {
                ways.clone_from(wished);
            }
        }
    }
}

/// One way in the list.
pub(crate) struct Listed {
    pub(crate) saved: String,
    pub(crate) label: String,
    /// What the label does not say.
    pub(crate) address: Option<String>,
    pub(crate) in_use: bool,
    /// The server does not take this device's sign-in there.
    pub(crate) refused: bool,
    pub(crate) unused: Option<Unused>,
    /// It is one of the person's own. Else the server told of this address itself.
    pub(crate) own: bool,
    /// The server told of it, and this device was paired with it directly.
    pub(crate) paired: bool,
    pub(crate) direct: Direct,
    /// It was told over SSH, and this device was given a session for it: the person can take it away.
    pub(crate) given: bool,
    /// Which others go with it.
    pub(crate) takes_along: Option<&'static str>,
    /// What else is to be said of it.
    pub(crate) note: Option<&'static str>,
    /// It told of it, and nothing encrypts it.
    pub(crate) unencrypted: Option<NotEncrypted>,
}

impl Listed {
    /// Whether it can be taken away, where so many are the person's own: the last of those stays.
    pub(crate) fn goes(&self, own: usize) -> bool {
        self.own && own > 1 || self.paired || self.given
    }
}

/// How many of them are the person's own.
pub(crate) fn own_of(ways: &[Listed]) -> usize {
    ways.iter().filter(|way| way.own).count()
}

/// Whether this device can be paired directly with an address that the server told.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Direct {
    /// It is not offered.
    No,
    Can,
    /// Another one is being paired.
    Waits,
    /// The machine lets this device in without Talia Connect for now, and gives it nothing lasting.
    Out,
    /// It is being paired.
    Now,
}

/// What is said and asked at an address at home that the server told and that nothing encrypts.
pub(crate) struct NotEncrypted {
    /// The person said yes for this server.
    pub(crate) allowed: bool,
    /// The question stands here, once for all of the server's: at the first one that is known to
    /// lie at home.
    pub(crate) asks: bool,
}

/// Where the server tells an address on Tailscale over SSH and is too old to let this device in there.
const OLDER: &str = "This machine is on Tailscale too. Update talia on it to connect that way by \
                     itself, or add its Tailscale address with “Add route”.";

/// Whether this device was given a session over SSH for this address, or for any.
fn is_given(view: &View, origin: Option<&str>) -> bool {
    let mut beside = { view.found.beside.iter() }.filter(|one| over_ssh(&one.own));
    beside.any(|one| origin.is_none_or(|origin| one.found.origin == origin))
}

impl App {
    pub(crate) fn lists_ways(&self, environment_id: &str) -> bool {
        self.machines.routes.open.contains(environment_id)
    }

    pub fn toggle_ways(&mut self, environment_id: &str) {
        let routes = &mut self.machines.routes;
        if !routes.open.remove(environment_id) {
            routes.open.insert(environment_id.to_owned());
        }
        routes.removing = None;
    }

    /// The ways to a server, the first one first.
    pub(crate) fn listed_ways(&self, machine: &Machine) -> Vec<Listed> {
        let id = &machine.environment_id;
        let ways = self.ways_of(machine);
        let used = self.way_in_use(machine);
        let way = { self.screen_of(id) }.and_then(|main| main.view.way.as_ref());
        let refused = way.map_or(&[][..], |way| &way.refused);
        let view = self.screen_of(id).map(|main| &main.view);
        let pairs = used.is_some() && way.is_some_and(|way| way.pairs);
        let account_only =
            |origin: &str| view.is_some_and(|view| view.found.is_account_only(origin));
        // What was paired before is not used where the account alone opens the address.
        let is_paired = |origin: &str| {
            view.is_some_and(|view| view.found.is_paired(origin)) && !account_only(origin)
        };
        let direct = |found: &Found| {
            let now = view.and_then(|view| view.pairing.as_deref());
            let waits = found.asks() && !self.allows_unencrypted(machine);
            // One that needs no account goes on without that.
            let is_done = is_paired(&found.origin) && !refused.contains(&found.origin)
                || view.is_some_and(|view| view.found.is_beside(&found.origin));
            match now {
                Some(now) if now == found.origin => Direct::Now,
                _ if !pairs || waits || is_done || account_only(&found.origin) => Direct::No,
                Some(_) => Direct::Waits,
                None if self.without_connect(id).is_some() => Direct::Out,
                None => Direct::Can,
            }
        };
        let mut listed: Vec<Listed> = { ways.iter() }
            .map(|saved| Listed {
                saved: saved.clone(),
                label: self.way_label(machine, saved),
                address: (!matches!(Kind::of(saved), Kind::Ssh | Kind::Connect))
                    .then(|| saved.trim_end_matches('/').to_owned()),
                in_use: used == Some(saved),
                refused: refused.contains(saved),
                unused: self.unused(machine, saved),
                own: true,
                paired: false,
                direct: Direct::No,
                given: false,
                takes_along: match view {
                    Some(view) if over_connect(saved) && !view.found.paired.is_empty() => {
                        Some("The addresses that were paired directly go with it.")
                    }
                    Some(view) if over_ssh(saved) && is_given(view, None) => {
                        Some("The addresses that were found over it go with it.")
                    }
                    _ => None,
                },
                note: (over_ssh(saved) && view.is_some_and(|view| view.found.older))
                    .then_some(OLDER),
                unencrypted: None,
            })
            .collect();
        let found = { self.screen_of(id) }.map(|main| main.view.found.among(ways));
        let allowed = self.allows_unencrypted(machine);
        let answers = { self.screen_of(id) }.and_then(|main| main.view.unencrypted.answers.clone());
        let mut asked = false;
        for (at, found) in found.unwrap_or_default() {
            let unencrypted = found.asks().then(|| {
                // A name may lead anywhere. Without a yes nothing goes there, so there is nothing to
                // ask until it led home. A yes can always be taken back.
                let at_home =
                    allowed || !found.is_name() || answers.as_deref() == Some(&*found.origin);
                let asks = at_home && !asked;
                asked |= asks;
                NotEncrypted { allowed, asks }
            });
            let one = Listed {
                saved: found.origin.clone(),
                label: self.way_label(machine, &found.origin),
                address: Some(found.origin.clone()),
                in_use: used == Some(&*found.origin),
                refused: refused.contains(&found.origin),
                unused: None,
                own: false,
                paired: is_paired(&found.origin),
                direct: direct(found),
                given: (!found.asks() || allowed)
                    && view.is_some_and(|view| is_given(view, Some(&found.origin))),
                takes_along: None,
                note: None,
                unencrypted,
            };
            listed.insert(at, one);
        }
        let dragged = { self.machines.routes.dragged.as_ref() }.filter(|(of, _)| of == id);
        if let Some((_, order)) = dragged {
            // One that came during the drag goes behind the others until it is let go.
            let place = |one: &Listed| order.iter().position(|way| *way == one.saved);
            listed.sort_by_key(|one| place(one).unwrap_or(usize::MAX));
        }
        listed
    }

    /// The addresses that a machine tells over SSH and that the person took away, each with what it is
    /// called.
    pub(crate) fn removed_ways(&self, machine: &Machine) -> Vec<(String, String)> {
        let screen = self.screen_of(&machine.environment_id);
        let removed = screen.map_or(&[][..], |main| &main.view.found.removed);
        { removed.iter() }
            .map(|one| {
                let label = routes::label_as(&one.origin, one.kind());
                (one.origin.clone(), label)
            })
            .collect()
    }

    /// "Use again".
    pub fn use_way_again(&mut self, environment_id: &str, address: &str) {
        if let Some(main) = self.screen_of_mut(environment_id) {
            main.act(Action::UseFound {
                origin: address.to_owned(),
                yes: true,
            });
        }
    }

    /// The question before a way is taken away, or its Cancel.
    pub fn ask_to_remove_way(&mut self, way: Option<(&str, &str)>) {
        self.machines.routes.removing = way.map(|(id, saved)| (id.to_owned(), saved.to_owned()));
    }

    /// The server and the way that are asked about, as long as it can be taken away.
    pub(crate) fn way_to_remove(&self) -> Option<(&Machine, Listed)> {
        let (of, saved) = self.machines.routes.removing.as_ref()?;
        let mut known = self.machines.known.iter();
        let machine = known.find(|one| one.environment_id == *of)?;
        let ways = self.listed_ways(machine);
        let own = own_of(&ways);
        let mut ways = ways.into_iter();
        let way = ways.find(|way| way.saved == *saved && way.goes(own))?;
        Some((machine, way))
    }

    /// The question goes with its page and with its way, and does not come up again by itself. True
    /// when one was taken away.
    pub(super) fn drop_unseen_way(&mut self) -> bool {
        if self.machines.routes.removing.is_none() {
            return false;
        }
        let page = self.main().and_then(Main::settings_page);
        let unseen = page != Some(Page::Environments) || self.way_to_remove().is_none();
        if unseen {
            self.machines.routes.removing = None;
        }
        unseen
    }

    /// Takes one way to a server away, with its own token. A connection over it goes over to the
    /// ways that are left.
    pub fn remove_way(&mut self, environment_id: &str, saved: &str, tx: &mut Tx) {
        self.machines.routes.removing = None;
        // One that was paired directly is among the saved ways only where the person paired it by hand.
        let own = { self.machines.ways.get(environment_id) }
            .is_some_and(|ways| ways.iter().any(|way| same_address(way, saved)));
        if !own
            && let Some(main) = self.screen_of_mut(environment_id)
            && main.view.found.is_paired(saved)
        {
            main.act(Action::Unpair(saved.to_owned()));
            return;
        }
        if !own
            && let Some(main) = self.screen_of_mut(environment_id)
            && is_given(&main.view, Some(saved))
        {
            main.act(Action::UseFound {
                origin: saved.to_owned(),
                yes: false,
            });
            return;
        }
        let (id, way) = (environment_id.to_owned(), saved.to_owned());
        let (of, at) = (id.clone(), way.clone());
        let change = Change::RemoveWay {
            environment_id: of.clone(),
            origin: at.clone(),
        };
        self.keep_change(
            change,
            Some(tx),
            move |store| {
                let given = { over_ssh(&at).then(|| store.given_over_ssh(&of)) }.flatten();
                store.remove_way(&of, &at).map(|gone| (gone, given))
            },
            move |app, removed, _| {
                app.read_machines();
                match removed {
                    Ok((true, given)) => {
                        app.ssh_is_to_end(&id, given);
                        // "Save again" is not to bring it back.
                        app.let_go_unkept(|held| held.environment_id == id && held.origin == way);
                        app.goes_without(&id, &way);
                    }
                    // It is gone already, or the only one by now: the list says so.
                    Ok((false, _)) => app.machines.forget_save_again(&id, &way),
                    Err(error) => {
                        app.say(format!("Could not remove the route: {error}"));
                        // "Save again" was pressed before.
                        app.save_asked_again();
                    }
                }
            },
        );
    }

    /// "Pair directly", for an address that the server told itself.
    pub fn pair_directly(&mut self, environment_id: &str, address: &str) {
        if let Some(main) = self.screen_of_mut(environment_id) {
            main.act(Action::PairDirectly(address.to_owned()));
        }
    }

    /// A way is not saved any more.
    pub(super) fn goes_without(&mut self, environment_id: &str, way: &str) {
        let known = |app: &Self| {
            let mut known = app.machines.known.iter();
            { known.find(|one| one.environment_id == environment_id) }.cloned()
        };
        let Some(machine) = known(self) else {
            return;
        };
        let place = (environment_id.to_owned(), way.to_owned());
        self.machines.locked.remove(&place);
        if over_ssh(way) && !self.ways_of(&machine).iter().any(|way| over_ssh(way)) {
            if self.machines.awaits_ssh(environment_id, None) {
                self.ssh_ends_given(environment_id);
            } else {
                self.ssh_unlink(environment_id);
            }
        }
        let target = self.ssh.target(environment_id);
        if let Some(main) = self.screen_of_mut(environment_id) {
            main.open_in.ssh = target;
            // Not where it was paired anew meanwhile.
            if main.sharing.saved.as_deref() == Some(way) {
                main.sharing.saved = Some(machine.origin);
            }
        }
        self.tell_ways(environment_id);
    }

    /// A way is dragged to another place in the list.
    pub fn drag_way(&mut self, environment_id: &str, saved: &str, to: usize) {
        let mut known = self.machines.known.iter();
        let Some(machine) = known.find(|one| one.environment_id == environment_id) else {
            return;
        };
        let listed = self.listed_ways(machine).into_iter();
        let mut ways: Vec<String> = listed.map(|one| one.saved).collect();
        let Some(from) = ways.iter().position(|way| way == saved) else {
            return;
        };
        let way = ways.remove(from);
        ways.insert(to.min(ways.len()), way);
        self.machines.routes.dragged = Some((environment_id.to_owned(), ways));
    }

    /// The drag is over: the order is kept, unless it was given up.
    pub fn let_way_go(&mut self, keep: bool) {
        if let Some((id, ways)) = self.machines.routes.dragged.take()
            && keep
        {
            self.order_ways(&id, ways);
        }
    }

    /// "Move up" and "Move down".
    pub fn move_way(&mut self, environment_id: &str, saved: &str, down: bool) {
        let mut known = self.machines.known.iter();
        let machine = known.find(|one| one.environment_id == environment_id);
        let at = machine.and_then(|one| {
            let mut listed = self.listed_ways(one).into_iter();
            listed.position(|way| way.saved == saved)
        });
        let to = at.and_then(|at| {
            if down {
                at.checked_add(1)
            } else {
                at.checked_sub(1)
            }
        });
        if let Some(to) = to {
            self.drag_way(environment_id, saved, to);
            self.let_way_go(true);
        }
    }

    /// The order is shown at once, and that of the saved ones is again as it was when it cannot be
    /// kept. The client keeps the place of those that the server told.
    fn order_ways(&mut self, environment_id: &str, all: Vec<String>) {
        let id = environment_id.to_owned();
        let mut known = self.machines.known.iter();
        let Some(machine) = known.find(|one| one.environment_id == id) else {
            return;
        };
        let listed = self.listed_ways(machine);
        if listed.iter().map(|one| &one.saved).eq(&all) {
            return;
        }
        let is_own = |way: &&String| { listed.iter() }.any(|one| one.own && one.saved == **way);
        let ways: Vec<String> = all.iter().filter(is_own).cloned().collect();
        let same = self.ways_of(machine) == ways;
        // The way over the account may be among them before the client knows it.
        if let Some(main) = self.screen_of_mut(&id) {
            Arc::make_mut(&mut main.view.found).order.clone_from(&all);
            main.act(Action::NewOrder(all));
        }
        if same {
            return;
        }
        self.machines.ways.insert(id.clone(), ways.clone());
        let wished = &mut self.machines.routes.wished;
        let under_way = wished.get(&id).map_or(0, |(_, count)| *count);
        wished.insert(id.clone(), (ways.clone(), under_way + 1));
        let of = id.clone();
        self.keep(
            None,
            move |store| store.order_ways(&of, &ways),
            move |app, kept, _| {
                let wished = &mut app.machines.routes.wished;
                if let Some((_, count)) = wished.get_mut(&id) {
                    *count -= 1;
                    if *count == 0 {
                        wished.remove(&id);
                    }
                }
                app.read_machines();
                match kept {
                    Ok(true) => {}
                    Ok(false) => {
                        let words = "They were changed at the same time. The list shows them as \
                                     they are now.";
                        let notice = Notice::warning("The order of the routes was not kept");
                        app.notify_shown(notice.text(words));
                    }
                    Err(error) => {
                        app.say(format!("Could not keep the order of the routes: {error}"));
                    }
                }
            },
        );
    }
}
