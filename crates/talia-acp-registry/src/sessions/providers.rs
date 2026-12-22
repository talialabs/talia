//! The providers an agent lets a person set: `server.listAcpRegistryProviders`,
//! `setAcpRegistryProvider` and `disableAcpRegistryProvider` (ACP
//! `providers/*`). Headers may hold keys: they go to the agent and nowhere else,
//! and no list carries them back.

use talia_contracts_rpc::{
    AcpRegistryDisableProviderInput, AcpRegistryListProvidersInput, AcpRegistrySetProviderInput,
};
use talia_kernel::ReleaseReason;

use super::*;
use crate::configuration::{opaque, web_url};

const MOST_HEADERS: usize = 32;
/// How long an agent that was told of a provider has to end by itself.
const GRACE: Duration = Duration::from_secs(5);

/// A value that is taken whole or not at all (`boundedOpaqueValue`).
fn whole(value: &Value, most: i64) -> Option<&str> {
    opaque(value.as_str()?, most)
}

/// The agent's list as the settings page takes it.
fn shown(answer: &Value) -> Vec<Value> {
    let listed = answer["providers"]
        .as_array()
        .into_iter()
        .flatten()
        .take(64);
    let shown = listed.filter_map(|provider| {
        let id = whole(&provider["providerId"], 256)?;
        let supported = provider["supported"].as_array().into_iter().flatten();
        let supported: Vec<&str> = supported
            .filter_map(|protocol| whole(protocol, 64))
            .take(16)
            .collect();
        let current = &provider["current"];
        let base = current["baseUrl"].as_str().and_then(web_url);
        let current = whole(&current["apiType"], 64)
            .zip(base)
            .map(|(api, base)| json!({"apiType": api, "baseUrl": base}));
        Some(json!({
            "providerId": id,
            "supported": supported,
            "required": provider["required"] == true,
            "current": current,
        }))
    });
    shown.collect()
}

fn refused_change(message: String) -> Refusal {
    Refusal::bare(Reason::ProviderConfigurationFailed, message)
}

impl Sessions {
    /// Asks the agent for one thing about its providers and ends it: kindly
    /// after a change, which it may write down only when it is asked to end.
    async fn managed(
        &self,
        operation: Operation,
        target: &Target,
        method: &str,
        params: Value,
        too_slow: &str,
    ) -> Result<Value, Refusal> {
        let clock = self.clock();
        let asked = async {
            let runtime = self.greet(operation, target).await?;
            let offers = !runtime.initialized()["agentCapabilities"]["providers"].is_null();
            let answer = match offers {
                true => runtime.request(method, params).await,
                false => Err(AcpError::request(
                    METHOD_NOT_FOUND,
                    "ACP agent does not advertise provider configuration support",
                )),
            };
            let answer = answer.map_err(|error| failure(operation, &error));
            Ok::<_, Refusal>((runtime, answer))
        };
        let answered = clock::timeout(&*clock, TIMEOUT, asked).await;
        let (runtime, answer) = answered.unwrap_or_else(|| {
            let reason = match operation {
                Operation::ProvidersList => Reason::ProvidersListFailed,
                _ => Reason::ProviderConfigurationFailed,
            };
            Err(Refusal::bare(reason, too_slow))
        })?;
        match operation {
            Operation::ProvidersList => runtime.kill(),
            _ => runtime.terminate(GRACE).await,
        }
        answer
    }

    async fn providers(&self, target: &Target) -> Result<Vec<Value>, Refusal> {
        let asked = self.managed(
            Operation::ProvidersList,
            target,
            "providers/list",
            json!({}),
            "The ACP provider list request timed out.",
        );
        Ok(shown(&asked.await?))
    }

    /// `server.listAcpRegistryProviders`
    pub async fn list_providers(
        &self,
        input: AcpRegistryListProvidersInput,
    ) -> Result<Value, Refusal> {
        let target = self.target(&input.project_id, &input.instance_id).await?;
        if !target.configurable {
            return Err(Refusal::bare(
                Reason::ProvidersUnsupported,
                "The ACP agent does not advertise provider configuration.",
            ));
        }
        Ok(json!({"providers": self.providers(&target).await?}))
    }

    /// Ends the sessions of the instance before what they talk to changes
    /// (`closeInstance`).
    async fn close_sessions(&self, instance: &ProviderInstanceId) -> Result<(), ()> {
        let reads = self.reads.get();
        // Every one is tried; one that stays is said after.
        let mut failed = false;
        for thread in reads.threads_to_recover().await.map_err(|_| ())? {
            let Ok(records) = reads.recovery_records(&thread).await else {
                failed = true;
                continue;
            };
            for session in records.provider_sessions {
                let over = matches!(
                    session.status,
                    SessionStatus::Stopped | SessionStatus::Error
                );
                if over || session.provider_instance_id != *instance {
                    continue;
                }
                let detail = Some("ACP provider configuration changed.".to_owned());
                let reason = ReleaseReason::ManualShutdown;
                let released = self.running.get().release(&session.id, reason, detail);
                failed |= released.await.is_err();
            }
        }
        if failed { Err(()) } else { Ok(()) }
    }

    /// Changes what the agent has, and has it looked at anew.
    async fn change_provider(
        &self,
        target: &Target,
        method: &str,
        params: Value,
        too_slow: &str,
    ) -> Result<(), Refusal> {
        let changed = self.managed(Operation::ProvidersSet, target, method, params, too_slow);
        changed.await?;
        let id = target.id.as_str();
        for ((other, _), cache) in self
            .caches
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
        {
            if other == id {
                cache
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .forget();
            }
        }
        // The look takes as long as a test session, and nothing waits for it.
        if let Some(snapshots) = self.snapshots.get() {
            let (snapshots, id) = (Arc::clone(snapshots), target.id.clone());
            tokio::spawn(async move { snapshots.account_changed(&id).await });
        }
        Ok(())
    }

    /// `server.setAcpRegistryProvider`
    pub async fn set_provider(&self, input: AcpRegistrySetProviderInput) -> Result<Value, Refusal> {
        let _changing = self.changing.lock().await;
        let target = self.target(&input.project_id, &input.instance_id).await?;
        let asked =
            serde_json::to_value(&input).map_err(|error| refused_change(error.to_string()))?;
        let headers = asked["headers"].as_object();
        if headers.is_some_and(|headers| headers.len() > MOST_HEADERS) {
            return Err(refused_change(
                "ACP provider configuration accepts at most 32 headers.".to_owned(),
            ));
        }
        let id = asked["providerId"].as_str().unwrap_or_default();
        let api = asked["apiType"].as_str().unwrap_or_default();
        let listed = self.providers(&target).await?;
        let provider = listed.iter().find(|provider| provider["providerId"] == id);
        let supports = |provider: &&Value| {
            let supported = provider["supported"].as_array().into_iter().flatten();
            supported.into_iter().any(|protocol| protocol == api)
        };
        if !provider.as_ref().is_some_and(supports) {
            return Err(refused_change(format!(
                "Provider {id} does not support {api}."
            )));
        }
        self.close_sessions(&target.id).await.map_err(|()| {
            refused_change(
                "Could not stop live sessions before updating the ACP provider.".to_owned(),
            )
        })?;
        let mut params = json!({"providerId": id, "apiType": api, "baseUrl": asked["baseUrl"]});
        if let Some(headers) = headers {
            params["headers"] = json!(headers);
        }
        let too_slow = "The ACP provider configuration request timed out.";
        self.change_provider(&target, "providers/set", params, too_slow)
            .await?;
        Ok(json!({"configured": true}))
    }

    /// `server.disableAcpRegistryProvider`
    pub async fn disable_provider(
        &self,
        input: AcpRegistryDisableProviderInput,
    ) -> Result<Value, Refusal> {
        let _changing = self.changing.lock().await;
        let target = self.target(&input.project_id, &input.instance_id).await?;
        let id = input.provider_id.as_str();
        let listed = self.providers(&target).await?;
        match listed.iter().find(|provider| provider["providerId"] == id) {
            None => {
                return Err(refused_change(format!(
                    "Provider {id} was not advertised by the ACP agent."
                )));
            }
            Some(provider) if provider["required"] == true => {
                return Err(refused_change(format!(
                    "Provider {id} is required and cannot be disabled."
                )));
            }
            Some(_) => {}
        }
        self.close_sessions(&target.id).await.map_err(|()| {
            refused_change(
                "Could not stop live sessions before disabling the ACP provider.".to_owned(),
            )
        })?;
        let too_slow = "The ACP provider disable request timed out.";
        let params = json!({"providerId": id});
        self.change_provider(&target, "providers/disable", params, too_slow)
            .await?;
        Ok(json!({"disabled": true}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_carries_no_headers_and_no_odd_values() {
        let listed = shown(&json!({"providers": [
            {
                "providerId": "main",
                "supported": ["openai", " padded ", "anthropic"],
                "required": false,
                "current": {
                    "apiType": "openai",
                    "baseUrl": "https://example.test/v1",
                    "headers": {"Authorization": "secret"},
                },
            },
            {"providerId": " padded", "supported": [], "required": true},
            {"providerId": "local", "supported": [], "required": true, "current": {
                "apiType": "openai", "baseUrl": "file:///etc/passwd",
            }},
        ]}));
        assert_eq!(
            listed,
            [
                json!({
                    "providerId": "main",
                    "supported": ["openai", "anthropic"],
                    "required": false,
                    "current": {"apiType": "openai", "baseUrl": "https://example.test/v1"},
                }),
                json!({"providerId": "local", "supported": [], "required": true, "current": null}),
            ]
        );
    }
}
