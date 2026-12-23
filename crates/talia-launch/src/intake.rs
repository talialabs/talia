//! `ThreadMessageIntake.launchThread` (`ThreadMessageIntake.ts:358-418`): the
//! uploads of the first message are claimed around the launch.

use serde_json::{Value, json};
use talia_contracts::OrchestrationV2ThreadLaunchInput as LaunchInput;
use talia_kernel::{DispatchError, cause};
use talia_web::claims;

use crate::error::{LaunchError, Underlying};
use crate::launch::Launcher;
use crate::strategy::Checked;

impl Launcher {
    pub(crate) async fn intake(
        &self,
        mut input: LaunchInput,
        strategy: Checked,
    ) -> Result<Value, LaunchError> {
        let Some(message) = input.initial_message.as_mut().and_then(Option::as_mut) else {
            return self.run(input, strategy).await;
        };
        let sent: Vec<Value> = message
            .attachments
            .iter()
            .map(|attachment| json!(attachment))
            .collect();
        claims::check_limits(&sent).map_err(LaunchError::Attachment)?;
        if !sent.iter().any(claims::is_pending) {
            return self.run(input, strategy).await;
        }
        let Some(thread_id) = input.thread_id.clone().flatten() else {
            return Err(LaunchError::Attachment(
                "Uploaded attachments need a thread id at launch.".to_owned(),
            ));
        };
        let services = self.services();
        let directory = services.options.get().state_dir.join("attachments");
        let uuids = &services.env.get().uuids;
        let claimed = claims::claim(&directory, thread_id.as_str(), &sent, uuids.as_ref())
            .await
            .map_err(LaunchError::Attachment)?;

        // The claimed records keep the shape of the ones sent.
        let rewritten = rewrite(message, &sent, &claimed.attachments);
        // A document whose upload left no text gets it now, as upstream's claim
        // does.
        if rewritten.is_ok()
            && let Some(texts) = self.texts()
        {
            texts.prepare(&message.attachments).await;
        }
        let outcome = match rewritten {
            Ok(()) => self.run(input, strategy).await,
            Err(error) => Err(error),
        };
        match &outcome {
            Ok(result) => {
                let accepted: Vec<Value> = result["projection"]["messages"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|message| message["attachments"].as_array())
                    .flatten()
                    .cloned()
                    .collect();
                claims::release_unused(&directory, &claimed.paths, &accepted).await;
            }
            Err(error) if not_accepted(error) => claims::release(&claimed.paths).await,
            // The message may have been committed with these files.
            Err(_) => {}
        }
        outcome
    }
}

fn rewrite(
    message: &mut talia_contracts::OrchestrationV2ThreadLaunchInputInitialMessage,
    sent: &[Value],
    claimed: &[Value],
) -> Result<(), LaunchError> {
    let broken = |error: serde_json::Error| LaunchError::Attachment(cause(error).to_string());
    message.attachments = serde_json::from_value(json!(claimed)).map_err(broken)?;
    if let Some(context) = message.context.as_mut().and_then(Option::as_mut) {
        let mut value = json!(context);
        claims::remap_context(&mut value, sent, claimed);
        *context = serde_json::from_value(value).map_err(broken)?;
    }
    Ok(())
}

/// Whether the launch certainly stored no message.
fn not_accepted(error: &LaunchError) -> bool {
    match error {
        LaunchError::ProviderDisabled { .. }
        | LaunchError::Unbuilt(_)
        | LaunchError::Refused(_)
        | LaunchError::Attachment(_) => true,
        LaunchError::Stopped | LaunchError::Cancelled => false,
        LaunchError::Operation {
            operation, cause, ..
        } => match *operation {
            "resolve-project" | "read-receipt" => true,
            "create-thread" | "dispatch-message" => {
                let Underlying::Dispatch(error) = cause else {
                    return false;
                };
                match **error {
                    DispatchError::Dispatch { .. } | DispatchError::EventStream { .. } => false,
                    // Reading the thread can fail after the message was committed.
                    DispatchError::Projection { .. } => *operation != "create-thread",
                    _ => true,
                }
            }
            _ => false,
        },
    }
}
