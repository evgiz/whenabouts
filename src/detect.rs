use std::ops::Range;

use crate::clause::Clause;
use crate::language::Language;
use crate::tokenize::{Token, tokenize};

/// A time expression found by [`Language::detect`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Detection {
    /// Byte range of the expression in the query.
    pub(crate) span: Range<usize>,
    pub(crate) clause: Clause,
}

impl Language {
    /// Finds the time expressions in `query`.
    pub(crate) fn detect(&self, query: &str) -> Vec<Detection> {
        let tokens = tokenize(query);

        let found = find_phrases(self, &tokens);
        let found = combine_neighbours(self, &tokens, found);

        found
            .into_iter()
            .filter(|found| !found.partial && found.clause.is_specific())
            .map(|found| Detection {
                span: tokens[found.start].span.start..tokens[found.end - 1].span.end,
                clause: found.clause,
            })
            .collect()
    }
}

/// A phrase found in the tokens.
struct Found {
    /// Token range.
    start: usize,
    end: usize,
    clause: Clause,
    partial: bool,
}

/// Goes through the tokens from left to right, taking the longest phrase at each point.
fn find_phrases(language: &Language, tokens: &[Token]) -> Vec<Found> {
    let mut found = Vec::new();
    let mut start = 0;
    while start < tokens.len() {
        match longest_phrase_at(language, tokens, start)
            .filter(|longest| !is_overtaken(language, tokens, longest))
        {
            Some(longest) => {
                start = longest.end;
                found.push(longest);
            }
            None => start += 1,
        }
    }
    found
}

/// The longest phrase that starts at the token `start`.
fn longest_phrase_at(language: &Language, tokens: &[Token], start: usize) -> Option<Found> {
    language
        .phrases_from(&tokens[start].text)
        .filter_map(|phrase| {
            let (len, clause) = phrase.matches(language, tokens, start)?;
            Some(Found {
                start,
                end: start + len,
                clause,
                partial: phrase.partial,
            })
        })
        // On a tie the last phrase wins, so added phrases override earlier ones.
        .max_by_key(|found| found.end)
}

/// Whether a phrase starting at a word inside `found` reaches further, like
/// "winter holiday" in "from the winter holiday".
fn is_overtaken(language: &Language, tokens: &[Token], found: &Found) -> bool {
    (found.start + 1..found.end)
        .filter(|&start| !tokens[start].text.starts_with(char::is_numeric))
        .filter_map(|start| longest_phrase_at(language, tokens, start))
        .any(|later| later.end > found.end)
}

/// Combines times next to each other: "mai" + "i fjor" → May last year.
/// Order doesn't matter, so "i fjor mai" works too.
fn combine_neighbours(language: &Language, tokens: &[Token], found: Vec<Found>) -> Vec<Found> {
    let mut combined: Vec<Found> = Vec::new();
    for next in found {
        if let Some(previous) = combined.last_mut() {
            let between = &tokens[previous.end..next.start];
            let close = between.len() <= 1
                && between
                    .iter()
                    .all(|token| language.joiners.contains(&token.text));

            if close
                && in_order(&previous.clause, &next.clause)
                && let Some(clause) = previous.clause.combine(&next.clause)
            {
                previous.end = next.end;
                previous.clause = clause;
                previous.partial = false;
                continue;
            }
        }
        combined.push(next);
    }
    combined
}

/// Whether two times next to each other may combine in this order. "last may"
/// is a time, but "may last" is not: "may" is a word of its own, and "last" or
/// "this" goes before what it is about. And "monday 17." is a time, but not
/// "17. monday". A modifier goes before a name, not a relative time: "this
/// last week" is not a time.
fn in_order(first: &Clause, second: &Clause) -> bool {
    !second.is_modifier()
        && !(first.is_bare_day() && second.has_weekday())
        && !(first.is_modifier() && second.anchor().is_some())
}
