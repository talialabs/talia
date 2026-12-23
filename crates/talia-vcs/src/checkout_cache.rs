//! The `fastWorktreeCheckout` setting (`GitManager.ts`): one cache of
//! checkouts for the server, where the platform can clone a folder, read into
//! each new worktree's settings and deleted when the setting goes off.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures_util::StreamExt;
use talia_app::{Phase, Registry};
use talia_git::CheckoutCache;
use talia_kernel::{Env, SettingsReader};
use tokio_util::sync::CancellationToken;

use crate::feature::Shared;

/// Under `<base>/caches`, as upstream. `None` where nothing can clone.
pub(crate) fn of(
    environment: &[(OsString, OsString)],
    base: &Path,
    home: &Path,
    env: &Env,
) -> Option<CheckoutCache> {
    let cloner = talia_git::native_cloner()?;
    let xdg = environment
        .iter()
        .find(|(name, _)| name == "XDG_CONFIG_HOME");
    Some(CheckoutCache::new(
        base.join("caches").join("worktree-checkouts"),
        cloner,
        home.to_owned(),
        xdg.map(|(_, folder)| PathBuf::from(folder)),
        Arc::clone(&env.uuids),
        Arc::clone(&env.clock),
    ))
}

/// Deletes the cache as soon as the setting goes off, not at the next
/// worktree.
async fn clear_when_off(settings: Arc<dyn SettingsReader>, cache: CheckoutCache) {
    let mut values = settings.values();
    let mut before = None;
    while let Some(settings) = values.next().await {
        let enabled = settings.fast_worktree_checkout;
        if !enabled && before != Some(false) {
            cache.clear();
        }
        before = Some(enabled);
    }
}

/// Follows the setting while the server runs.
pub(crate) fn follow(app: &mut Registry, services: &Shared) {
    if talia_git::native_cloner().is_none() {
        return;
    }
    let stop = CancellationToken::new();
    let (shared, stopped) = (services.clone(), stop.clone());
    app.on_start(Phase::StartWorkers, move |_| {
        let services = shared.get();
        if let Some(cache) = services.checkout_cache.clone() {
            let follow = clear_when_off(Arc::clone(&services.settings), cache);
            tokio::spawn(stopped.clone().run_until_cancelled_owned(follow));
        }
        std::future::ready(Ok(()))
    });
    app.on_stop(move || {
        stop.cancel();
        std::future::ready(Ok(()))
    });
}
