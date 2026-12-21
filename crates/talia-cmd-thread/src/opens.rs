//! The open history a thread keeps for the command palette:
//! `recordThreadOpen` of `packages/shared/src/paletteSearch.ts`.

use icu_normalizer::{ComposingNormalizerBorrowed, DecomposingNormalizerBorrowed};
use icu_properties::CodePointMapData;
use icu_properties::props::{GeneralCategory, GeneralCategoryGroup};
use talia_contracts::{
    Number, OrchestrationV2ThreadOpens as Opens, OrchestrationV2ThreadOpensPicksItem as Pick,
};
use talia_prims::js;

const DAY_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;
/// A score halves after this long without an open.
const HALF_LIFE_MS: f64 = 14.0 * DAY_MS;
/// Opens closer together than this count once toward the score.
const DEDUPE_MS: f64 = 10.0 * 60.0 * 1000.0;
const PICK_LIMIT: usize = 3;
/// In UTF-16 units.
const PICK_MAX_LENGTH: usize = 32;
const PICK_WINDOW_MS: f64 = 21.0 * DAY_MS;

/// The stats after an open at `at`. `query` is the palette query that picked the
/// thread, when it was opened from search.
pub(crate) fn record_open(previous: Option<&Opens>, at: i64, query: Option<&str>) -> Opens {
    // Milliseconds since 1970 are far below 2^53.
    #[allow(clippy::cast_precision_loss)]
    let at = at as f64;
    let pick = picked_query(query.unwrap_or_default());
    let mut picks: Vec<Pick> = previous
        .map(|previous| previous.picks.as_slice())
        .unwrap_or_default()
        .iter()
        .filter(|entry| at - entry.at.get() <= PICK_WINDOW_MS)
        .cloned()
        .collect();
    if !pick.is_empty() {
        picks.retain(|entry| entry.query != pick);
        picks.insert(
            0,
            Pick {
                query: pick,
                at: Number::new(at),
            },
        );
        picks.truncate(PICK_LIMIT);
    }
    let Some(previous) = previous else {
        return Opens {
            opened_at: Number::new(at),
            scored_at: None,
            score: Number::new(1.0),
            picks,
        };
    };
    let opened_at = previous.opened_at.get().max(at);
    let last_scored_at = previous
        .scored_at
        .flatten()
        .unwrap_or(previous.opened_at)
        .get();
    if at - last_scored_at < DEDUPE_MS {
        let scored_at = if last_scored_at == opened_at {
            previous.scored_at
        } else {
            Some(Some(Number::new(last_scored_at)))
        };
        return Opens {
            opened_at: Number::new(opened_at),
            scored_at,
            score: previous.score,
            picks,
        };
    }
    let decayed = previous.score.get() * decay(at - last_scored_at);
    Opens {
        opened_at: Number::new(opened_at),
        scored_at: (at != opened_at).then_some(Some(Number::new(at))),
        score: Number::new(decayed + 1.0),
        picks,
    }
}

fn decay(age_ms: f64) -> f64 {
    (-age_ms.max(0.0) / HALF_LIFE_MS).exp2()
}

/// `pickedQuery`: a query as a pick is stored and compared, folded and then cut
/// without splitting a surrogate pair.
fn picked_query(query: &str) -> String {
    let folded = fold_words(unwrap_query(query));
    let mut units = 0;
    let cut: String = folded
        .chars()
        .take_while(|ch| {
            units += ch.len_utf16();
            units <= PICK_MAX_LENGTH
        })
        .collect();
    js::trim(&cut).to_owned()
}

/// Without the quotes and spaces around a query.
fn unwrap_query(query: &str) -> &str {
    query.trim_matches(|ch| {
        matches!(ch, '"' | '\'' | '`' | '“' | '”' | '‘' | '’') || js::is_js_whitespace(ch)
    })
}

/// `foldWords`: case and accents folded, whitespace collapsed.
fn fold_words(text: &str) -> String {
    let composed = ComposingNormalizerBorrowed::new_nfc().normalize(text);
    // A character that folds to more or less than one UTF-16 unit stays.
    let in_place: String = composed
        .chars()
        .map(|ch| {
            if ch.is_ascii() || ch.len_utf16() != 1 {
                return ch;
            }
            let folded = fold_character(ch);
            let mut units = folded.chars();
            match (units.next(), units.next()) {
                (Some(one), None) if one.len_utf16() == 1 => one,
                _ => ch,
            }
        })
        .collect();
    js::to_lower_case(&in_place)
        .split(js::is_js_whitespace)
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn fold_character(ch: char) -> String {
    let categories = CodePointMapData::<GeneralCategory>::new();
    let decomposed = DecomposingNormalizerBorrowed::new_nfkd()
        .normalize(ch.encode_utf8(&mut [0; 4]))
        .into_owned();
    let bare: String = decomposed
        .chars()
        .filter(|&c| !GeneralCategoryGroup::Mark.contains(categories.get(c)))
        .collect();
    let mut folded = js::to_lower_case(&bare).replacen('ς', "σ", 1);
    // The first of each only, as `String.prototype.replace` does.
    if let Some(at) = folded.find(['‘', '’']) {
        folded.replace_range(at..at + '‘'.len_utf8(), "'");
    }
    if let Some((at, plain)) = folded
        .char_indices()
        .find_map(|(at, c)| stroke_letter(c).map(|plain| (at, (c, plain))))
    {
        folded.replace_range(at..at + plain.0.len_utf8(), plain.1);
    }
    folded
}

/// Letters with a stroke or no dot do not decompose.
fn stroke_letter(ch: char) -> Option<&'static str> {
    Some(match ch {
        'ł' => "l",
        'ø' => "o",
        'đ' | 'ð' => "d",
        'ħ' => "h",
        'ı' => "i",
        _ => return None,
    })
}
