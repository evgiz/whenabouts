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
        let mut found = combine_neighbours(self, &tokens, found);
        include_prepositions(self, &tokens, &mut found);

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
        let longest = longest_phrase_at(language, tokens, start)
            .map(|longest| longer_after_preposition(language, tokens, start, longest));

        match longest {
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

/// A phrase that starts with a preposition, like "from may", must not take a
/// word from a longer phrase that starts after the preposition: "from may 17"
/// is "may 17" with "from" in front, not "from may" and a stray "17". Gives
/// `found` unless that is the case.
fn longer_after_preposition(
    language: &Language,
    tokens: &[Token],
    start: usize,
    found: Found,
) -> Found {
    let after = |words: &&Vec<String>| {
        let rest = &tokens[start..];
        rest.len() > words.len()
            && words
                .iter()
                .zip(rest)
                .all(|(word, token)| *word == token.text)
    };
    language
        .prepositions
        .iter()
        .filter(after)
        .filter_map(|words| longest_phrase_at(language, tokens, start + words.len()))
        .filter(|longer| longer.end > found.end)
        .max_by_key(|longer| longer.end)
        .unwrap_or(found)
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

/// Includes the longest preposition before a time in its span: "2019" → "fra 2019",
/// "summer" → "in the summer".
fn include_prepositions(language: &Language, tokens: &[Token], found: &mut [Found]) {
    let mut free_from = 0;
    for found in found {
        let before = &tokens[free_from..found.start];
        let own = &tokens[found.start..found.end];
        let longest = language
            .prepositions
            .iter()
            // The phrase may already start with it, like "in" in "in may".
            .filter(|words| {
                let starts = words.len() <= own.len()
                    && own
                        .iter()
                        .zip(words.iter())
                        .all(|(token, word)| token.text == *word);
                !starts
            })
            .filter(|words| {
                words.len() <= before.len()
                    && before[before.len() - words.len()..]
                        .iter()
                        .zip(words.iter())
                        .all(|(token, word)| token.text == *word)
            })
            .map(Vec::len)
            .max();
        found.start -= longest.unwrap_or(0);
        free_from = found.end;
    }
}
