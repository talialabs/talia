//! The addresses that a machine tells itself, as ways beside those the app gives: taken from the
//! machine's configuration while it is reached over the person's account (`learnRoutes` in
//! upstream's `connection/registry.ts`). See [`FoundWays`].

use super::*;
use crate::connect::Yes;
use crate::network;
use crate::routes::tells_any;
use crate::ssh::over_ssh;

const ENDPOINTS: &str = "directEndpoints";

/// Where an item of the configuration's stream has the machine's addresses.
fn part(event: &Value) -> Option<&'static str> {
    match event["type"].as_str()? {
        "snapshot" => Some("config"),
        "discoveryUpdated" => Some("payload"),
        _ => None,
    }
}

/// What an item of the configuration's stream says of the machine's addresses.
fn endpoints(event: &Value) -> Option<&Value> {
    { event[part(event)?].get(ENDPOINTS) }.filter(|told| told.is_array())
}

/// Takes them out of the item.
fn withhold(event: &mut Value) {
    if let Some(part) = part(event)
        && let Some(part) = event[part].as_object_mut()
    {
        let taken = part.remove(ENDPOINTS);
        // The page says so, and not that there are none.
        if taken.is_some_and(|all| all.as_array().is_some_and(|all| !all.is_empty())) {
            part.insert(network::WITHHELD.to_owned(), true.into());
        }
    }
}

impl Worker {
    /// These ways, with the found ones between them, and whether each waits for the person's yes.
    /// They are there as long as the way over the account is; what is known of them stays, as the app
    /// may tell of that way late. Those that are in doubt come last.
    fn laid_out(&self, own: Vec<Route>) -> Vec<(Route, bool)> {
        let told = &self.ways.told;
        let account = { own.iter() }.find(|way| way.saved() == told.account);
        let machine = account.and_then(Route::account).cloned();
        let saved: Vec<String> = own.iter().map(|way| way.saved().to_owned()).collect();
        let mut all: Vec<_> = own.into_iter().map(|way| (way, false)).collect();
        let Some(machine) = machine else {
            return all;
        };
        let mut last = Vec::new();
        for (at, found) in told.among(&saved) {
            let waits = found.asks() && !self.ways.unencrypted.allowed;
            let (yes, mut direct) = (&self.ways.yes, self.ways.direct.iter());
            let way = match direct.find(|one| one.found.origin == found.origin) {
                Some(direct) => Route::direct(direct, &machine, yes),
                None => Route::found(found, &machine, yes),
            };
            if self.ways.doubts(&found.origin) {
                last.push((way, waits));
            } else {
                all.insert(at - last.len(), (way, waits));
            }
        }
        all.append(&mut last);
        all
    }

    /// These ways, with the found ones between them that are used.
    pub(super) fn with_found(&self, own: Vec<Route>) -> Vec<Route> {
        let all = self.laid_out(own).into_iter();
        all.filter(|(_, waits)| !waits)
            .map(|(way, _)| way)
            .collect()
    }

    /// The addresses that a yes would put before the way in use, until one is known to answer.
    pub(super) fn waiting(&self) -> Vec<Route> {
        if self.ways.unencrypted != Unencrypted::default() {
            return Vec::new();
        }
        let active = self.gate.active();
        let before = { self.laid_out(self.own_ways()).into_iter() }
            .take_while(|(way, _)| !way.is_same(&active));
        before
            .filter(|(_, waits)| *waits)
            .map(|(way, _)| way)
            .collect()
    }

    /// The network may be another one, where a name leads elsewhere: whether the person is asked about
    /// it is found out anew.
    pub(super) fn doubt_name(&mut self) {
        let named = |origin: &str| {
            { self.ways.told.all() }.any(|one| one.origin == origin && one.is_name())
        };
        if self
            .ways
            .unencrypted
            .answers
            .take_if(|one| named(one))
            .is_some()
        {
            self.publish_told();
        }
    }

    /// The person's yes, or its end. Whether that changes what an attempt does.
    pub(super) fn allow_unencrypted(&mut self, yes: bool) -> bool {
        if self.ways.unencrypted.allowed == yes {
            return false;
        }
        // What still goes by the last one ends, wherever it is held.
        self.ways.yes.take_back();
        self.ways.yes = Yes::new(yes);
        self.ways.unencrypted = Unencrypted {
            allowed: yes,
            answers: None,
        };
        self.publish_told();
        self.change_ways(self.own_ways())
    }

    /// The person's order, in which the saved ones may be told of a moment later. Whether that changes
    /// what an attempt does.
    pub(super) fn put_in_order(&mut self, order: Vec<String>) -> bool {
        self.forget_way();
        if self.ways.told.order != order {
            let mut told = FoundWays::clone(&self.ways.told);
            told.order = order;
            self.keep_told(told);
        }
        self.change_ways(self.own_ways())
    }

    /// Those the app gave, without the one that waits behind itself with its token of before, which
    /// [`Gate::change`] keeps there by itself.
    pub(super) fn own_ways(&self) -> Vec<Route> {
        let mut own: Vec<Route> = Vec::new();
        for way in self.gate.routes().iter().filter(|way| !way.is_found()) {
            if !own.iter().any(|one| one.saved() == way.saved()) {
                own.push(way.clone());
            }
        }
        own
    }

    pub(super) fn account_way(&self) -> Option<&str> {
        let mut all = self.gate.routes().iter();
        let way = all.find(|way| way.account().is_some())?;
        Some(way.saved())
    }

    /// What was found before, ahead of the first attempt.
    pub(super) async fn read_found(&mut self) {
        let Some(kept) = &self.kept else {
            return;
        };
        let (told, allowed, direct) = kept.read_found().await;
        self.ways.unencrypted.allowed = allowed;
        self.ways.yes = Yes::new(allowed);
        let mut told = told.unwrap_or_default();
        if !direct.ways.is_empty() {
            if told.account != direct.account {
                told.found.clear();
                told.account = direct.account;
            }
            told.paired = { direct.ways.iter() }
                .map(|one| one.found.clone())
                .collect();
            self.ways.direct = direct.ways;
        }
        self.ways.told = Arc::new(told);
        self.gate.change(self.with_found(self.own_ways()));
        self.publish_told();
    }

    /// Items of the machine's configuration, which came over the way in use. Those that stay in them
    /// are what the app offers to others, in a link or to another machine: where the way is not sure
    /// they are taken out, and the app offers the address that it reaches the machine at.
    pub(super) fn hear_addresses(&mut self, events: &mut [Value]) {
        for told in events.iter().filter_map(endpoints) {
            self.hear_told(told);
        }
        if self.gate.active().is_plain() {
            events.iter_mut().for_each(withhold);
        }
    }

    fn hear_told(&mut self, endpoints: &Value) {
        let Some(account) = self.account_way().map(str::to_owned) else {
            return;
        };
        let active = self.gate.active();
        // What somebody in between can change says nothing of the addresses: none comes, none goes.
        if over_ssh(active.saved()) || !active.is_sure() {
            return;
        }
        let by_account = active.account().is_some();
        let opens = by_account || active.is_found();
        let mut told = FoundWays::clone(&self.ways.told);
        let doubted = told.from_before || self.ways.direct.iter().any(|one| !one.sure);
        let changed = if !doubted {
            told.hear(endpoints, &account, opens)
        } else if !by_account {
            // It counts for those that are in doubt over the account alone, which is tried soon.
            false
        } else if tells_any(endpoints) {
            told.hear(endpoints, &account, opens);
            told.from_before = false;
            self.check_direct(&mut told);
            true
        } else {
            // Nothing goes for that. They have their places again until the next start.
            !std::mem::replace(&mut self.ways.checked, true)
        };
        if !changed {
            return;
        }
        // They came over another account.
        self.ways
            .direct
            .retain(|one| told.is_paired(&one.found.origin));
        self.keep_told(told);
        self.gate.change(self.with_found(self.own_ways()));
        // Those that were silent stay so: another one was found, not another network. One that goes
        // and comes back begins anew.
        self.ways.forget_gone(&self.gate);
        self.look(false);
    }

    fn keep_told(&mut self, told: FoundWays) {
        if let Some(kept) = &self.kept {
            kept.keep_found(&told);
        }
        let asks = |origin: &str| { told.all() }.any(|one| one.origin == origin && one.asks());
        self.ways.unencrypted.answers.take_if(|one| !asks(one));
        self.ways.told = Arc::new(told);
        self.publish_told();
    }

    pub(super) fn publish_told(&self) {
        let (found, unencrypted) = (Arc::clone(&self.ways.told), self.ways.unencrypted.clone());
        let pairing = self.ways.pairs_with();
        self.publish(|view| {
            view.found = found;
            view.pairing = pairing;
            view.unencrypted = unencrypted;
        });
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn every_item_that_names_addresses_is_withheld() {
        let all = json!([{"httpBaseUrl": "http://192.0.2.10:4773/", "kind": "lan"}]);
        for (kind, part) in [("snapshot", "config"), ("discoveryUpdated", "payload")] {
            let of = |inner: Value| json!({"type": kind, part: inner});
            for (told, left) in [
                (
                    json!({ENDPOINTS: all, "x": 1}),
                    json!({"x": 1, network::WITHHELD: true}),
                ),
                (json!({ENDPOINTS: [], "x": 1}), json!({"x": 1})),
                (json!({"x": 1}), json!({"x": 1})),
            ] {
                let mut event = of(told);
                withhold(&mut event);
                assert_eq!(event, of(left));
            }
        }
        let other = json!({"type": "settingsUpdated", "payload": {ENDPOINTS: all}});
        let mut event = other.clone();
        withhold(&mut event);
        assert_eq!(event, other);
    }
}
