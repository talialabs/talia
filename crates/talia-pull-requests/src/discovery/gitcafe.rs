//! `GitCafe` in `server.discoverSourceControl` (upstream `makeDiscovery`):
//! `cafe` says whose login it is, asked with the token saved in Settings where
//! there is one.

use super::{Auth, Discovery, GITCAFE, Item};
use crate::github::decoded_settings;
use crate::hosted::{Forge, LoginError, Token};

/// Upstream asks of the public host alone; a saved token is for it too.
const HOST: &str = "git.cafe";

impl Discovery {
    async fn gitcafe_token(&self) -> Result<Option<Token>, LoginError> {
        let Some(api) = self.hosted.as_deref() else {
            return Ok(None);
        };
        let (settings, providers) = api.logins.settings().host(Forge::GitCafe.kind());
        let settings = decoded_settings(&settings);
        api.logins.saved(&settings["token"], &providers).await
    }

    pub(super) async fn gitcafe(&self) -> Item {
        let saved = self.gitcafe_token().await;
        let token = saved.as_ref().ok().and_then(Option::as_ref);
        let env: Vec<(&str, &str)> = token
            .map(|token| ("CAFE_TOKEN", token.expose()))
            .into_iter()
            .collect();
        let provider = &GITCAFE;
        let auth = self.auth(
            &provider.cli,
            provider.auth_args,
            &self.cwd,
            &env,
            provider.parse,
        );
        let mut item = self
            .probe(
                provider.kind,
                provider.label,
                &provider.cli,
                &self.cwd,
                auth,
            )
            .await;
        // What `cafe` says of a failure is not trusted with the token it got.
        if let Some(token) = token {
            let detail = item.auth.detail.take();
            item.auth.detail = detail.map(|text| text.replace(token.expose(), "[redacted]"));
        }
        if let Err(error) = &saved {
            item.auth = Auth::new("unauthenticated")
                .host(HOST)
                .detail(&error.message);
        }
        item
    }
}
