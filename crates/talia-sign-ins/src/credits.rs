//! `provider.consumeResetCredit`: an account that has banked a reset of its
//! limits uses it up (`resetCreditCoordinator.ts`, `CodexDriver.ts`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use talia_codex::settings::Instance;
use talia_kernel::{Env, ProviderSnapshot, ProviderSnapshots};
use talia_model::ProviderInstanceId;
use talia_prims::clock::timeout;

use crate::codex;
use crate::flow::{Refused, refused};

/// What an error says was tried.
const OPERATION: &str = "consume-reset-credit";
/// So that an app-server that hangs does not hold the account.
const REDEEM_TIMEOUT: Duration = Duration::from_secs(20);

pub(crate) fn failed(detail: &str) -> Refused {
    refused(OPERATION, detail)
}

/// The key a redemption that nobody has heard of again is asked for with. It
/// costs credit, so another try has to be the same one.
type Pending = Arc<tokio::sync::Mutex<Option<String>>>;

/// The accounts, by where their login is: those with one login share credits.
#[derive(Default)]
pub(crate) struct Redemptions(Mutex<HashMap<String, Pending>>);

impl Redemptions {
    fn of(&self, account: String) -> Pending {
        let mut accounts = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(accounts.entry(account).or_default())
    }

    /// Uses a credit of a Codex account up: Codex's word for what came of it.
    pub async fn with_codex(&self, instance: &Instance, env: &Env) -> Result<Value, Refused> {
        let failed = || failed("Codex could not redeem the reset credit.");
        let pending = self.of(codex::login_key(&instance.home));
        let mut pending = pending.lock().await;
        let key = pending.get_or_insert_with(|| env.uuids.v4()).clone();
        let client = codex::connect(instance, env).await.map_err(|_| failed())?;
        let steps = async {
            codex::initialize(&client).await.ok()?;
            let params = json!({ "idempotencyKey": key });
            let method = "account/rateLimitResetCredit/consume";
            let answer = client.request(method, Some(params)).await.ok()?;
            let known = ["reset", "nothingToReset", "noCredit", "alreadyRedeemed"];
            let outcome = answer["outcome"].as_str()?;
            known.contains(&outcome).then(|| json!(outcome))
        };
        let outcome = timeout(&*env.clock, REDEEM_TIMEOUT, steps).await;
        client.close().await;
        let outcome = outcome.flatten().ok_or_else(failed)?;
        *pending = None;
        Ok(outcome)
    }
}

/// Reads the limits again after `outcome`: whether they are those after a reset.
/// A check that fails shows the ones before it again, so it is repeated.
pub(crate) async fn confirm(
    outcome: &Value,
    id: &ProviderInstanceId,
    snapshots: &dyn ProviderSnapshots,
    env: &Env,
) -> bool {
    let limits = |all: Vec<ProviderSnapshot>| {
        let own = all.into_iter().find(|one| &one.instance_id == id);
        own.map(|own| json!(own)["usageLimits"].take())
            .unwrap_or_default()
    };
    let before = limits(snapshots.current())["checkedAt"].take();
    let waits = [1, 2, 4].map(Duration::from_secs).map(Some);
    for wait in waits.into_iter().chain([None]) {
        let now = limits(snapshots.refresh(id).await);
        let is_new = !now.is_null() && now["checkedAt"] != before;
        if outcome != "reset" || (is_new && now["unavailable"]["reason"] != "probeFailed") {
            return true;
        }
        if let Some(wait) = wait {
            env.clock.sleep(wait).await;
        }
    }
    false
}
