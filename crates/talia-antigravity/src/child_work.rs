//! What the helpers of one subagent call did, for the view of a subagent's
//! thread (`readAntigravityChildWork`). `agy` keeps them where no thread of
//! talia's own is: in a transcript each.

use std::path::Path;

use serde_json::{Value, json};
use talia_acp::flavor::TranscriptQuery;
use talia_prims::js::trim;

use crate::records::{Records, Step, TRANSCRIPT_BYTES, is_native_id, step};
use crate::transcript::{BATCH_TRANSCRIPT_BYTES, arguments, cap, is_cut_envelope};

const STEP_TEXT_CAP: usize = 4_000;
const TOOL_INPUT_CAP: usize = 1_000;

/// The children of the call `query` names, each with its steps. Nothing where
/// the records do not prove which children the call started. Blocks.
#[must_use]
pub fn child_work(profile: &Path, query: &TranscriptQuery) -> Vec<Value> {
    let records = is_native_id(&query.session)
        .then(|| Records::open(profile))
        .flatten();
    let Some(records) = records else {
        return Vec::new();
    };
    let Some(invoke) = records.invoke(query) else {
        return Vec::new();
    };
    // One budget for the whole batch, so the answer stays small however many
    // children ran.
    let count = invoke.children.len().max(1) as u64;
    let bytes = TRANSCRIPT_BYTES.min(BATCH_TRANSCRIPT_BYTES / count);
    let children = invoke.children.iter().enumerate();
    children
        .map(|(index, child)| {
            let launch = invoke.launches.get(index);
            let role = launch.map_or("", |launch| launch.role.as_str());
            let prompt = launch.map_or("", |launch| launch.prompt.as_str());
            let transcript = records.tail_of(child, bytes);
            let truncated = transcript.as_ref().is_some_and(|(_, cut)| *cut);
            let steps = transcript.map(|(contents, _)| steps(&contents, prompt));
            json!({
                "conversationId": child.conversation,
                "role": role,
                "prompt": prompt,
                "steps": steps,
                "truncated": truncated,
            })
        })
        .collect()
}

/// The steps of a transcript, without the envelope around the launch's prompt
/// that opens it: the view shows the prompt already (`transcriptSteps`).
fn steps(contents: &str, prompt: &str) -> Vec<Value> {
    let prompt = trim(prompt);
    let opening = |step: &Step| {
        step.index == 0.0
            && step.kind == "SYSTEM_MESSAGE"
            && !prompt.is_empty()
            && (step
                .content
                .as_deref()
                .is_some_and(|it| it.contains(prompt))
                || is_cut_envelope(step, prompt))
    };
    contents
        .split('\n')
        .filter_map(step)
        .filter(|step| !opening(step))
        .map(|step| {
            let said = step.content.as_deref().or(step.error.as_deref());
            let calls: Vec<Value> = step
                .tool_calls
                .iter()
                .flatten()
                .map(|(name, sent)| {
                    let input = talia_json::stringify(&arguments(sent.as_ref()));
                    json!({"name": name, "input": cap(&input, TOOL_INPUT_CAP)})
                })
                .collect();
            #[expect(clippy::cast_possible_truncation)]
            let index = step.index as i64;
            json!({
                "index": index,
                "type": step.kind,
                "status": step.status,
                "text": said.map(|text| cap(text, STEP_TEXT_CAP)),
                "toolCalls": calls,
            })
        })
        .collect()
}
