//! The addresses that a machine tells itself, as ways beside those the app gives: taken from the
//! machine's configuration while it is reached over the person's account (`learnRoutes` in
//! upstream's `connection/registry.ts`). See [`FoundWays`].

use super::*;
use crate::ssh::over_ssh;

/// What an item of the configuration's stream says of the machine's addresses.
fn endpoints(event: &Value) -> Option<&Value> {
    let of = match event["type"].as_str()? {
        "snapshot" => &event["config"],
        "discoveryUpdated" => &event["payload"],
        _ => return None,
    };
    { of.get("directEndpoints") }.filter(|told| told.is_array())
}

impl Worker {
    /// These ways, with the found ones between them. Those are there as long as the way over the
    /// account is; what is known of them stays, as the app may tell of that way late.
    pub(super) fn with_found(&self, own: Vec<Route>) -> Vec<Route> {
        let told = &self.ways.told;
        let account = { own.iter() }.find(|way| way.saved() == told.account);
        let Some(machine) = account.and_then(Route::account).cloned() else {
            return own;
        };
        let saved: Vec<String> = own.iter().map(|way| way.saved().to_owned()).collect();
        let mut all = own;
        for (at, found) in told.among(&saved) {
            all.insert(at, Route::found(found, &machine));
        }
        all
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

    fn account_way(&self) -> Option<&str> {
        let mut all = self.gate.routes().iter();
        let way = all.find(|way| way.account().is_some())?;
        Some(way.saved())
    }

    /// What was found before, ahead of the first attempt.
    pub(super) async fn read_found(&mut self) {
        let Some(kept) = &self.kept else {
            return;
        };
        if let Some(told) = kept.read_found().await {
            self.ways.told = Arc::new(told);
            self.gate.change(self.with_found(self.own_ways()));
            self.publish_told();
        }
    }

    /// Items of the machine's configuration, which came over the way in use.
    pub(super) fn hear_addresses(&mut self, events: &[Value]) {
        for told in events.iter().filter_map(endpoints) {
            self.hear_told(told);
        }
    }

    fn hear_told(&mut self, endpoints: &Value) {
        let Some(account) = self.account_way().map(str::to_owned) else {
            return;
        };
        let active = self.gate.active();
        if over_ssh(active.saved()) {
            return;
        }
        let opens = active.account().is_some() || active.is_found();
        let mut told = FoundWays::clone(&self.ways.told);
        if !told.hear(endpoints, &account, opens) {
            return;
        }
        self.keep_told(told);
        if self.gate.change(self.with_found(self.own_ways())) {
            // Those that were silent stay so: another one was found, not another network. One that
            // goes and comes back begins anew.
            self.ways.forget_gone(&self.gate);
            self.look(false);
        }
    }

    fn keep_told(&mut self, told: FoundWays) {
        if let Some(kept) = &self.kept {
            kept.keep_found(&told);
        }
        self.ways.told = Arc::new(told);
        self.publish_told();
    }

    fn publish_told(&self) {
        let found = Arc::clone(&self.ways.told);
        self.publish(|view| view.found = found);
    }
}
