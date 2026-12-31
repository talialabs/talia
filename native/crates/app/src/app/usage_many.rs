//! The usage of several machines side by side (`UsagePage.tsx`, `usageSelection.ts`): which are
//! chosen in the header, what each is asked, and their answers added up.
//!
//! Every machine's screen reads for itself, over its own connection. The page on the shown screen
//! says which period, and a screen is asked for it once it is connected. A screen that has not
//! answered for that period is left out of the sums and named, never counted as zero.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use talia_native_client::connection::State as Connection;
use talia_native_client::time::Millis;
use talia_native_client::usage::{self, Answer, Ask, Usage, Window};

use super::pages::Page;
use super::usage_rest::{Outcome, Place};
use super::{App, Main};
use talia_native_client::usage::prices::Target;

/// What the page keeps about the machines.
#[derive(Debug, Default)]
pub struct State {
    /// The machines taken out of the choice. None: all of them, also ones linked later.
    left_out: BTreeSet<String>,
    /// The list of machines is open.
    open: bool,
    /// The order of its rows, held while it is open so that a pin does not move a row
    /// (`useOrderWhileOpen`).
    order: Vec<String>,
    /// Of a screen that is not shown: the read it followed, as the shown screen and its number.
    followed: Option<(String, u64)>,
    /// And the read of the limits.
    limits_followed: Option<(String, u64)>,
    /// The sums of the last look, so that a redraw does not add them up again.
    sums: Cache,
}

#[derive(Debug, Default)]
struct Cache(Mutex<Option<(Key, Arc<Usage>)>>);

/// What the sums were made of.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Key {
    answers: Vec<(String, u64)>,
    hidden: Vec<usage::Provider>,
}

/// Where a machine stands (`UsageEnvironmentFilter`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Ready,
    Scanning,
    Refreshing,
    Unavailable,
    UpdateRequired,
    Connecting,
}

impl Status {
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::Ready => "Ready",
            Self::Scanning => "Scanning…",
            Self::Refreshing => "Refreshing…",
            Self::Unavailable => "Unavailable",
            Self::UpdateRequired => "Update required",
            Self::Connecting => "Connecting…",
        }
    }
}

/// One machine of the list.
pub struct Machine<'a> {
    pub id: String,
    pub label: String,
    /// Its screen. None until it could be opened.
    pub main: Option<&'a Main>,
    pub shown: bool,
    pub chosen: bool,
}

impl Machine<'_> {
    /// The screen answered, or is answering, for what the page asks now.
    fn follows(&self, round: &(String, u64)) -> bool {
        self.shown
            || self
                .main
                .is_some_and(|main| main.usage.many.followed.as_ref() == Some(round))
    }

    fn connected(&self) -> bool {
        self.main
            .is_some_and(|main| matches!(main.view.connection, Connection::Connected { .. }))
    }
}

/// What is added up of the chosen machines.
pub struct Totals {
    pub window: Window,
    pub usage: Arc<Usage>,
    /// Older figures: new ones are being read, or could not be.
    pub stale: bool,
    /// And they are being read.
    pub reading: bool,
    /// Some chosen machine is still reading.
    pub partial: bool,
}

/// The chosen machines, and what the page can say of them.
pub struct Together {
    /// Each with its id, its name, whether it is counted, where it stands and whether it is
    /// pinned. In the list's order: pinned ones first.
    pub machines: Vec<(String, String, bool, Status, bool)>,
    pub totals: Option<Totals>,
    /// Why some chosen machine is not in the sums, one line each.
    pub missing: Vec<String>,
    /// And what else is to know of the sums.
    pub notes: Vec<String>,
}

impl State {
    /// A new visit of the page chooses all machines.
    pub(super) fn opened(&mut self) {
        self.left_out.clear();
        self.open = false;
    }

    #[must_use]
    pub fn open(&self) -> bool {
        self.open
    }

    #[must_use]
    pub fn chosen(&self, id: &str) -> bool {
        !self.left_out.contains(id)
    }

    #[must_use]
    pub fn all_chosen(&self) -> bool {
        self.left_out.is_empty()
    }
}

impl App {
    /// Every machine the app knows, the shown one among them, in the sidebar's order.
    #[must_use]
    pub fn usage_machines(&self) -> Vec<Machine<'_>> {
        let Some(main) = self.main() else {
            return Vec::new();
        };
        let shown = self.machines.current.clone().unwrap_or_default();
        let chosen = |id: &str| main.usage.many.chosen(id);
        let mut all: Vec<Machine<'_>> = (self.machines.known.iter())
            .filter(|one| !self.is_switched_off(&one.environment_id))
            .map(|one| {
                let id = one.environment_id.clone();
                let is_shown = id == shown;
                Machine {
                    main: if is_shown {
                        Some(main)
                    } else {
                        self.machines.parked(&id)
                    },
                    label: one.label.clone(),
                    shown: is_shown,
                    chosen: chosen(&id),
                    id,
                }
            })
            .collect();
        if !all.iter().any(|one| one.shown) {
            all.insert(
                0,
                Machine {
                    label: main.environment.clone(),
                    main: Some(main),
                    shown: true,
                    chosen: chosen(&shown),
                    id: shown,
                },
            );
        }
        all
    }

    /// The screen of a machine, shown or not.
    pub(super) fn usage_screen(&mut self, id: &str) -> Option<&mut Main> {
        if self.machines.current.as_deref().unwrap_or_default() == id {
            self.main_mut()
        } else {
            self.machines.parked_main(id)
        }
    }

    fn usage_round(&self) -> (String, u64) {
        let shown = self.machines.current.clone().unwrap_or_default();
        let asked = self.main().map_or(0, |main| main.usage.asked());
        (shown, asked)
    }

    /// Asks the machines that are not shown for what the page shows. True when something was asked.
    pub(crate) fn usage_tick(&mut self, now: Millis) -> bool {
        self.credit_tick();
        self.credit_settles();
        self.segment_settles();
        let priced = self.prices_tick(now);
        self.follow_tick(now) || priced
    }

    /// Asks the other chosen machines for what the shown page reads.
    fn follow_tick(&mut self, now: Millis) -> bool {
        let round = self.usage_round();
        let Some(main) = self.main() else {
            return false;
        };
        if main.page() != Some(Page::Usage) || round.1 == 0 || main.usage.rates_pending() {
            return false;
        }
        let (days, at) = (main.usage.days(), main.usage.asked_at());
        let fresh = main.usage.rates_round() == round.1;
        let left_out = main.usage.many.left_out.clone();
        let hidden = main.usage.hidden().to_vec();
        let mut asked = false;
        for (id, other) in self.machines.parked_mut() {
            if left_out.contains(id)
                || !matches!(other.view.connection, Connection::Connected { .. })
            {
                continue;
            }
            if other.usage.many.followed.as_ref() != Some(&round) {
                other.usage.many.followed = Some(round.clone());
                other.usage.set_days(days);
                if fresh {
                    other.usage.stop_waiting();
                    other.refresh_usage(at);
                } else {
                    other.load_usage(at);
                }
                asked = true;
            }
            if other.usage.many.limits_followed.as_ref() != Some(&round) {
                other.usage.many.limits_followed = Some(round.clone());
                other.look_at_limits(now, &hidden);
                asked = true;
            }
        }
        asked
    }

    /// Has every chosen machine read its limits again, because the user asked.
    pub fn refresh_all_limits(&mut self, now: Millis) {
        self.credit_bind();
        let before = self.of_limits(|places, hidden, _| usage::pools::read_at(places, hidden));
        if let Some(main) = self.main_mut() {
            main.usage.reads.by_hand = Some(before);
            main.usage.reads.settled = false;
        }
        let Some(main) = self.main() else {
            return;
        };
        let left_out = main.usage.many.left_out.clone();
        let hidden = main.usage.hidden().to_vec();
        let shown = self.machines.current.clone().unwrap_or_default();
        // Also a machine that is not ticked, where a credit's lock waits for its reading.
        let reached: Vec<String> = { self.usage_machines().into_iter() }
            .filter(|one| {
                !left_out.contains(&one.id)
                    || (one.main).is_some_and(|main| self.credit_waits_for(&one.id, main))
            })
            .map(|one| one.id)
            .collect();
        if reached.contains(&shown)
            && let Some(main) = self.main_mut()
        {
            main.refresh_limits(now, false, &hidden);
        }
        for (id, other) in self.machines.parked_mut() {
            if reached.iter().any(|one| one == id)
                && matches!(other.view.connection, Connection::Connected { .. })
            {
                other.refresh_limits(now, false, &hidden);
            }
        }
    }

    pub fn open_usage_machines(&mut self, open: bool) {
        let order = if open {
            (self.usage_together().machines.into_iter())
                .map(|row| row.0)
                .collect()
        } else {
            Vec::new()
        };
        if let Some(main) = self.main_mut() {
            main.usage.many.order = order;
            main.usage.many.open = open;
        }
    }

    pub fn choose_all_usage_machines(&mut self, all: bool) {
        let ids: BTreeSet<String> = if all {
            BTreeSet::new()
        } else {
            self.usage_machines()
                .into_iter()
                .map(|one| one.id)
                .collect()
        };
        if let Some(main) = self.main_mut() {
            main.usage.many.left_out = ids;
            main.usage.hovered = None;
        }
    }

    pub fn toggle_usage_machine(&mut self, id: &str) {
        if let Some(main) = self.main_mut() {
            let left_out = &mut main.usage.many.left_out;
            if !left_out.remove(id) {
                left_out.insert(id.to_owned());
            }
            main.usage.hovered = None;
        }
    }

    /// The chosen machines and their sums.
    #[must_use]
    pub fn usage_together(&self) -> Together {
        let machines = self.usage_machines();
        let round = self.usage_round();
        let empty = Together {
            machines: Vec::new(),
            totals: None,
            missing: Vec::new(),
            notes: Vec::new(),
        };
        let Some(main) = self.main() else {
            return empty;
        };
        let wanted = Window::local(main.usage.days(), main.usage.asked_at());
        let mut listed = Vec::new();
        let mut missing = Vec::new();
        let mut counted = Vec::new();
        let mut kept = Vec::new();
        let mut partial = false;
        let mut retained = false;
        // Whether some machine has figures of just this window. Else those of a window that has
        // moved on since are better than none.
        let exact = machines.iter().any(|one| {
            let screen = one.main.filter(|_| one.chosen && one.follows(&round));
            let shown = screen.and_then(|main| main.usage.shown());
            shown.is_some_and(|shown| shown.window == wanted)
        });
        for one in &machines {
            let follows = one.follows(&round);
            let screen = one.main.filter(|_| follows);
            let problem = screen.and_then(|main| main.usage.problem());
            let loading = screen.is_some_and(|main| main.usage.loading());
            let shown = screen.and_then(|main| main.usage.shown());
            let old = shown.is_some_and(|shown| shown.usage.mismatch.is_some());
            let status = if problem.is_some() {
                Status::Unavailable
            } else if old {
                Status::UpdateRequired
            } else if !one.connected() && (!one.shown || (loading && shown.is_some())) {
                Status::Connecting
            } else if loading && shown.is_none() {
                Status::Scanning
            } else if loading {
                Status::Refreshing
            } else if shown.is_some() {
                Status::Ready
            } else {
                Status::Connecting
            };
            let pinned = main.machine_pinned(&one.id);
            listed.push((
                one.id.clone(),
                one.label.clone(),
                one.chosen,
                status,
                pinned,
            ));
            if !one.chosen {
                continue;
            }
            match shown {
                Some(shown) if shown.window == wanted => counted.push((one, shown)),
                Some(shown) => kept.push((one, shown)),
                None => {}
            }
            let counts = shown.is_some_and(|shown| {
                shown.window == wanted || (!exact && shown.window.days == wanted.days)
            });
            retained |= counts;
            if let Some(why) = problem {
                missing.push(if counts {
                    format!(
                        "{}: These figures are older, the last read failed. {why}",
                        one.label
                    )
                } else {
                    format!("{}: This environment could not report usage.", one.label)
                });
            } else if counts && loading && !one.connected() {
                missing.push(format!(
                    "{}: Not connected; these figures are older.",
                    one.label
                ));
            } else if shown.is_none_or(|shown| shown.window != wanted) {
                if loading {
                    partial = true;
                    missing.push(format!("{}: Still scanning; not counted yet.", one.label));
                } else {
                    missing.push(format!("{}: Not connected; not counted.", one.label));
                }
            }
        }
        // Nothing for the new period yet, or it could not be read: what was last answered stays,
        // faded.
        let mut stale = counted.is_empty() && (partial || retained) && !kept.is_empty();
        if stale {
            let window = kept[0].1.window.clone();
            kept.retain(|(_, shown)| shown.window == window);
            counted = kept;
        }
        let of = |wanted: fn(&Main) -> bool| {
            (counted.iter()).any(|(one, _)| one.main.is_some_and(wanted))
        };
        let reading = of(|main| main.usage.loading());
        stale |= reading || of(|main| main.usage.problem().is_some());
        let answers: Vec<Answer<'_>> = (counted.iter())
            .map(|(one, shown)| Answer {
                id: &one.id,
                label: &one.label,
                summary: shown.summary(),
            })
            .collect();
        let hidden = main.usage.hidden().to_vec();
        let key = Key {
            answers: (counted.iter())
                .map(|(one, shown)| (one.id.clone(), shown.number))
                .collect(),
            hidden,
        };
        let mut notes = Vec::new();
        let totals = counted.first().map(|(_, shown)| {
            let mut cache =
                (main.usage.many.sums.0.lock()).unwrap_or_else(std::sync::PoisonError::into_inner);
            let usage = match &*cache {
                Some((of, usage)) if *of == key => usage.clone(),
                _ => {
                    let usage = Arc::new(usage::merge(&answers, &key.hidden));
                    *cache = Some((key.clone(), usage.clone()));
                    usage
                }
            };
            for &(at, direction) in &usage.mismatches {
                let Some(answer) = answers.get(at) else {
                    continue;
                };
                notes.push(mismatch(answer.label, direction));
            }
            if !usage.duplicates.is_empty() {
                notes.push(format!(
                    "Counted once across environments sharing a transcript directory: {}",
                    usage.duplicates.join(", ")
                ));
            }
            Totals {
                window: shown.window.clone(),
                usage,
                stale,
                reading,
                partial,
            }
        });
        // Pinned first (`orderPinnedEnvironmentsFirst`), or as the open list has them.
        listed.sort_by_key(|row| !row.4);
        if main.usage.many.open {
            let order = &main.usage.many.order;
            listed.sort_by_key(|row| {
                order
                    .iter()
                    .position(|id| *id == row.0)
                    .unwrap_or(order.len())
            });
        }
        Together {
            machines: listed,
            totals,
            missing,
            notes,
        }
    }

    /// The sums of one model over the machines that are counted, for its dialog.
    #[must_use]
    pub fn usage_of_model(&self, provider: usage::Provider, model: &str) -> Usage {
        let Some(main) = self.main() else {
            return Usage::default();
        };
        let cache =
            (main.usage.many.sums.0.lock()).unwrap_or_else(std::sync::PoisonError::into_inner);
        let counted = cache.as_ref().map(|(key, _)| key.answers.clone());
        drop(cache);
        let machines = self.usage_machines();
        let answers: Vec<Answer<'_>> = (counted.iter().flatten())
            .filter_map(|(id, number)| {
                let one = machines.iter().find(|one| &one.id == id)?;
                let shown = one.main?.usage.shown()?;
                (shown.number == *number).then(|| Answer {
                    id: &one.id,
                    label: &one.label,
                    summary: shown.summary(),
                })
            })
            .collect();
        usage::merge_model(&answers, provider, model)
    }

    /// Every model name the chosen machines' answers hold, and their own prices and mappings.
    #[must_use]
    pub fn usage_model_names(&self) -> Vec<String> {
        let mut names = BTreeSet::new();
        for one in self.usage_machines().iter().filter(|one| one.chosen) {
            let Some(main) = one.main else {
                continue;
            };
            if let Some(shown) = main.usage.shown() {
                let buckets = shown.summary()["buckets"].as_array();
                names.extend(
                    (buckets.into_iter().flatten())
                        .filter_map(|bucket| bucket["model"].as_str().map(str::to_owned)),
                );
            }
        }
        if let Some(main) = self.main() {
            for target in main.price_targets() {
                names.extend(target.models().into_iter().map(str::to_owned));
            }
        }
        names.into_iter().collect()
    }

    /// What the chosen machines' agents wait to be allowed, each with its machine.
    #[must_use]
    pub fn usage_asks_together(&self) -> Vec<(Machine<'_>, Ask)> {
        let round = self.usage_round();
        let mut all = Vec::new();
        for one in self.usage_machines() {
            if !one.chosen || !one.follows(&round) {
                continue;
            }
            let Some(main) = one.main else {
                continue;
            };
            for ask in main.usage_asks() {
                all.push((
                    Machine {
                        id: one.id.clone(),
                        label: one.label.clone(),
                        ..one
                    },
                    ask,
                ));
            }
        }
        all
    }

    pub fn toggle_usage_ask_of(&mut self, id: &str, instance: &str) {
        if let Some(main) = self.usage_screen(id) {
            main.toggle_usage_ask(instance);
        }
    }

    /// Answers the question for each machine with the agents that stood under the button.
    pub fn answer_usage_asks_of(&mut self, allow: bool, drawn: &[(String, String)], now: Millis) {
        let shown = self.machines.current.clone().unwrap_or_default();
        let at = self.main().map_or(now, |main| main.usage.asked_at());
        let mut machines: Vec<&String> = drawn.iter().map(|one| &one.0).collect();
        machines.dedup();
        for id in machines {
            let instances: Vec<String> = (drawn.iter())
                .filter(|one| &one.0 == id)
                .map(|one| one.1.clone())
                .collect();
            // Another machine reads the same period again; the shown one begins a new one.
            let when = if *id == shown { now } else { at };
            if let Some(main) = self.usage_screen(id) {
                main.answer_usage_asks(allow, &instances, when);
            }
        }
    }
}

/// `formatUsageContractMismatch`.
fn mismatch(label: &str, direction: &str) -> String {
    if direction == "serverBehind" {
        format!("{label} runs an older server version and is excluded from totals.")
    } else {
        format!(
            "This client is older than the server on {label}; its usage is excluded from totals."
        )
    }
}

impl App {
    /// The machines "Apply to" offers, as they are now, kept in the shown screen's dialog. A screen
    /// that waits for a save hears what came of it.
    pub(super) fn prices_tick(&mut self, now: Millis) -> bool {
        let settled = self.collect_price_writes(now);
        let Some(main) = self.main() else {
            return settled;
        };
        let Some(editor) = main.prices_editor() else {
            return settled;
        };
        let machines = self.usage_machines();
        let places: Vec<Place> = { machines.iter() }
            .map(|one| Place {
                id: one.id.clone(),
                shown: one.shown,
                target: one.main.map_or_else(
                    || Target {
                        label: one.label.clone(),
                        unavailable: Some("Offline".to_owned()),
                        ..Target::default()
                    },
                    Main::own_price_target,
                ),
            })
            .collect();
        if editor.places() == places {
            return settled;
        }
        let first = editor.places().is_empty();
        // The dialog begins with the page's choice.
        let left_out = first.then(|| main.usage.many.left_out.clone());
        if first {
            let others: Vec<String> = { places.iter() }
                .filter(|one| !one.shown)
                .map(|one| one.id.clone())
                .collect();
            for id in others {
                if let Some(main) = self.parked_screen(&id) {
                    main.check_session();
                }
            }
        }
        if let Some(main) = self.main_mut() {
            main.price_places(places, left_out);
        }
        true
    }

    /// The screen of a machine that is not shown.
    fn parked_screen(&mut self, id: &str) -> Option<&mut Main> {
        let mut parked = self.machines.parked_mut();
        parked.find(|(one, _)| *one == id).map(|(_, main)| main)
    }

    /// "Apply to": all machines, or none.
    pub fn apply_prices_to_all(&mut self, all: bool) {
        let Some(main) = self.main_mut() else {
            return;
        };
        let left_out = match main.prices_editor() {
            Some(editor) if !all => editor.places().iter().map(|one| one.id.clone()).collect(),
            _ => BTreeSet::new(),
        };
        main.leave_out_of_prices(left_out);
    }

    /// "Apply to": one machine in or out.
    pub fn toggle_price_place(&mut self, id: &str) {
        let Some(main) = self.main_mut() else {
            return;
        };
        let Some(editor) = main.prices_editor() else {
            return;
        };
        let mut left_out: BTreeSet<String> = { editor.places().iter() }
            .filter(|one| !editor.chosen(&one.id))
            .map(|one| one.id.clone())
            .collect();
        if !left_out.remove(id) {
            left_out.insert(id.to_owned());
        }
        main.leave_out_of_prices(left_out);
    }

    /// "Save changes", or "Retry failed saves": each machine is written over its own connection and
    /// answers for itself.
    pub fn save_prices(&mut self) {
        let origin = self.usage_round().0;
        let Some(main) = self.main_mut() else {
            return;
        };
        let Some((number, drafts, ids)) = main.begin_price_save(&origin) else {
            return;
        };
        for id in ids {
            let shown = id == origin;
            let screen = if shown {
                self.main_mut()
            } else {
                self.parked_screen(&id)
            };
            if let Some(screen) = screen {
                screen.write_prices(&origin, number, &drafts);
            }
        }
    }

    /// Takes what the machines answered to the saves that wait, on every screen.
    fn collect_price_writes(&mut self, now: Millis) -> bool {
        let machines = self.usage_machines();
        let ids: Vec<(String, bool)> = { machines.iter() }
            .map(|one| (one.id.clone(), one.shown))
            .collect();
        drop(machines);
        let mut changed = false;
        for (origin, shown) in &ids {
            let screen = if *shown {
                self.main()
            } else {
                self.machines.parked(origin)
            };
            let Some(editor) = screen.and_then(|one| one.usage.prices.as_ref()) else {
                continue;
            };
            let Some(attempt) = &editor.attempt else {
                continue;
            };
            let number = attempt.number;
            let mut news = Vec::new();
            for one in &attempt.destinations {
                if one.outcome != Outcome::Saving {
                    continue;
                }
                let there = ids.iter().find(|(id, _)| *id == one.id);
                let there = there.and_then(|(id, shown)| {
                    if *shown {
                        self.main()
                    } else {
                        self.machines.parked(id)
                    }
                });
                let outcome = match there {
                    // Listed and never reached, or gone from the list.
                    None => Outcome::Failed(format!(
                        "Not saved: {}",
                        if ids.iter().any(|(id, _)| *id == one.id) {
                            "Offline"
                        } else {
                            "Environment removed"
                        }
                    )),
                    Some(there) => { there.usage.price_writes.get(origin) }
                        .filter(|write| write.0 == number)
                        .map_or(Outcome::Unknown, |write| write.1.clone()),
                };
                if outcome != Outcome::Saving {
                    news.push((one.id.clone(), outcome));
                }
            }
            if news.is_empty() {
                continue;
            }
            let screen = if *shown {
                self.main_mut()
            } else {
                self.parked_screen(origin)
            };
            if let Some(screen) = screen {
                screen.heard_price_writes(&news, now);
                changed = true;
            }
        }
        changed
    }
}
