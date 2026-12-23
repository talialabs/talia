//! Where a query stands in a line of a terminal: the web app's `findThreadSearchOccurrences`
//! (`shared/threadSearch.ts`), for letters that do not change their length when folded. A space in
//! the query stands for any run of white space. Composed and decomposed spellings of one letter are
//! not the same here, as they are there.

use crate::quotes::space;

/// As the web app folds a letter: lower case, and the curly quotes as straight ones.
fn fold(letter: char) -> char {
    match letter {
        '\u{130}' => 'i',
        '\u{3c2}' => '\u{3c3}',
        '\u{2018}' | '\u{2019}' => '\'',
        '\u{201c}' | '\u{201d}' => '"',
        letter => letter.to_lowercase().next().unwrap_or(letter),
    }
}

/// The query's words between runs of white space, the empty ones at the ends included.
fn words(query: &[char]) -> Vec<&[char]> {
    let mut words = Vec::new();
    let (mut from, mut blank) = (0, false);
    for (at, &letter) in query.iter().enumerate() {
        if space(letter) && !blank {
            words.push(&query[from..at]);
        }
        if !space(letter) && blank {
            from = at;
        }
        blank = space(letter);
    }
    words.push(if blank { &[] } else { &query[from..] });
    words
}

/// Where a match that starts at `at` ends.
fn ends(line: &[char], words: &[&[char]], mut at: usize) -> Option<usize> {
    for (index, word) in words.iter().enumerate() {
        if index > 0 {
            let run = line[at..].iter().take_while(|&&c| space(c)).count();
            if run == 0 {
                return None;
            }
            at += run;
        }
        if !line[at..].starts_with(word) {
            return None;
        }
        at += word.len();
    }
    Some(at)
}

/// The matches of `query` in `line`, one after the other, as ranges of letters.
#[must_use]
pub fn occurrences(line: &str, query: &str) -> Vec<(usize, usize)> {
    let line: Vec<char> = line.chars().map(fold).collect();
    let query: Vec<char> = query.chars().map(fold).collect();
    let mut found = Vec::new();
    if query.is_empty() {
        return found;
    }
    let words = words(&query);
    // A run of spaces at the start is looked for only where one starts.
    let leading = words[0].is_empty();
    let mut at = 0;
    while at < line.len() {
        let inside = leading && at > 0 && space(line[at - 1]);
        match ends(&line, &words, at).filter(|&end| end > at && !inside) {
            Some(end) => {
                found.push((at, end));
                at = end;
            }
            None => at += 1,
        }
    }
    found
}
