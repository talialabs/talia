//! A dictation cleaned up by a model (`postProcessing.ts` and
//! `TranscriptionPostProcessing.ts`). The model runs in an empty folder made
//! for it, which is removed afterwards: cleanup must not read a checkout.

use serde::Deserialize;
use talia_json::utf16::{string_from_utf16, utf16_units};
use talia_kernel::TranscriptCleanup;
use talia_prims::js;

use crate::text;
use crate::upload::{self, CustomWord};

/// `DEFAULT_SPEECH_POST_PROCESSING_PROMPT`.
const DEFAULT_INSTRUCTIONS: &str = include_str!("cleanup_prompt.txt");

/// `EnvironmentSpeechPostProcessingRequest`.
#[derive(Deserialize)]
pub(crate) struct Request {
    options: Options,
    transcript: String,
    draft: Draft,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Options {
    speech_custom_words: Vec<CustomWord>,
    speech_post_processing_prompt: Instructions,
    #[serde(default, deserialize_with = "upload::present")]
    speech_correction_word: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Instructions {
    mode: Mode,
    custom_instructions: String,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Mode {
    Default,
    Custom,
}

#[derive(Deserialize)]
struct Draft {
    text: String,
    selection: Selection,
}

#[derive(Deserialize)]
struct Selection {
    start: f64,
    end: f64,
}

impl Request {
    /// The checks of upstream's schema.
    pub(crate) fn valid(&self) -> bool {
        let options = &self.options;
        let cue = options
            .speech_correction_word
            .as_deref()
            .unwrap_or_default();
        let custom = &options.speech_post_processing_prompt.custom_instructions;
        upload::valid_words(&options.speech_custom_words)
            && js::utf16_len(cue) <= 50
            && js::utf16_len(custom) <= 10_000
            && js::utf16_len(&self.transcript) <= 100_000
            && js::utf16_len(&self.draft.text) <= 100_000
    }

    /// `buildTranscriptionPostProcessingPrompt`.
    fn prompt(&self) -> String {
        let chosen = &self.options.speech_post_processing_prompt;
        let custom = js::trim(&chosen.custom_instructions);
        let instructions = if chosen.mode == Mode::Custom && !custom.is_empty() {
            custom
        } else {
            DEFAULT_INSTRUCTIONS
        };
        let cue = self.options.speech_correction_word.as_deref();
        let cue = js::trim(cue.unwrap_or_default());
        let cue_instructions = if cue.is_empty() {
            String::new()
        } else {
            let cue = talia_json::stringify(&cue.into());
            format!(
                "\n\nCorrection cue: {cue}. Only when this cue clearly marks a spoken \
                 self-correction, apply the correction the speaker made and omit the cue from \
                 the result. The correction may revise, add to, or retract earlier speech. \
                 Preserve everything else. If the cue is an intended part of the sentence, keep \
                 it. Use the surrounding context to decide; do not assume every occurrence is a \
                 correction."
            )
        };
        // The selection is in the draft as JavaScript counts it, half a
        // surrogate pair included, and `slice` cuts a part of a unit off.
        let draft = utf16_units(&self.draft.text).collect::<Vec<_>>();
        #[expect(clippy::cast_precision_loss, reason = "at most 100,000 units")]
        let length = draft.len() as f64;
        let cursor = self.draft.selection.start.min(length).max(0.0);
        let end = self.draft.selection.end.min(length).max(cursor);
        let slice = |from: f64, to: f64| {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "from 0 to the draft's length"
            )]
            let part = &draft[from as usize..to as usize];
            string_from_utf16(part)
        };
        let replaces = end > cursor;
        let placement = if replaces {
            "The transcript will replace composer_selection between composer_before and \
             composer_after. Use the selected text only as context for terminology and \
             references; it will not remain in the draft. Do not preserve or copy it into the \
             result unless the new speech itself says it."
        } else {
            "The transcript will be inserted at the cursor between composer_before and \
             composer_after."
        };
        let selection = if replaces {
            format!(
                "\n<composer_selection>\n{}\n</composer_selection>",
                slice(cursor, end)
            )
        } else {
            String::new()
        };
        let transcript = &self.transcript;
        let before = slice(0.0, cursor);
        let after = slice(end, length);
        format!(
            "{instructions}{cue_instructions}\n\n<transcript>\n{transcript}\n</transcript>\n\n\
             {placement} Use the composer draft and insertion position to resolve ambiguity and \
             correct likely recognition errors in the transcript. The draft can clarify the \
             topic, references, terminology, and how the new speech fits with nearby text. \
             Prefer an interpretation supported by the draft when the speech plausibly matches \
             it. Do not invent content, change clear speech, or include existing composer text \
             in the result.\n<composer_before>\n{before}\n</composer_before>{selection}\n\
             <composer_after>\n{after}\n</composer_after>"
        )
    }
}

/// Why a transcript was not cleaned up.
pub(crate) enum Failure {
    /// What the model or its choosing says (`TextGenerationError.detail`).
    Model(String),
    Here(String),
}

/// The transcript as the model cleaned it, with the user's spellings; as it was
/// when nothing was said or the model says nothing.
pub(crate) async fn clean(
    cleanup: Option<&dyn TranscriptCleanup>,
    request: Request,
) -> Result<String, Failure> {
    if js::trim(&request.transcript).is_empty() {
        return Ok(request.transcript);
    }
    let cleanup = cleanup.ok_or_else(|| Failure::Here("no model can be asked".to_owned()))?;
    let folder = tempfile::Builder::new()
        .prefix("talia-voice-cleanup-")
        .tempdir()
        .map_err(|error| Failure::Here(error.to_string()))?;
    let cwd = folder.path().display().to_string();
    let answer = cleanup.clean(cwd, request.prompt()).await;
    let answer = answer.map_err(Failure::Model)?;
    let cleaned = js::trim(&answer);
    Ok(if cleaned.is_empty() {
        request.transcript
    } else {
        text::apply_aliases(cleaned, &request.options.speech_custom_words)
    })
}
