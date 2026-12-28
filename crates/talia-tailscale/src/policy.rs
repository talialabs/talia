//! Whether the administrator of this computer lets other devices in: the part of
//! upstream's managed policy that Tailscale Serve asks for (`limits.clients`). Nothing
//! else of the policy is enforced by the server.

use talia_managed_policy::read;
use talia_prims::Clock;

pub use talia_managed_policy::Places;

/// Why no other device may be let in, for a person; None where one may.
pub async fn denial(places: &Places, clock: &dyn Clock) -> Option<String> {
    match read(places, clock).await {
        Ok(policy) => policy
            .filter(|policy| !policy.remote_clients)
            .map(|policy| {
                format!(
                    "{}'s policy does not allow connecting from other devices.",
                    policy.organization
                )
            }),
        Err(unusable) => Some(format!(
            "The policy that an administrator set for this computer ({}) cannot be used: {}. \
             Until it is repaired talia opens nothing to other devices.",
            unusable.path.display(),
            unusable.why
        )),
    }
}
