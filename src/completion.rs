//! Suggestions for finishing the time expression at the end of a query.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::ops::Range;

use crate::clause::Clause;
use crate::date::Date;
use crate::detect::Detection;
use crate::language::Language;
use crate::tokenize::{Token, tokenize};

/// How many tokens before a phrase are read along with it: enough for a time
/// it joins and the word between.
const CONTEXT_TOKENS: usize = 12;

/// How many characters a query that is a single word needs before it is completed, unless it is a number.
const MIN_TYPED_CHARS: usize = 2;

/// How much each thing counts towards a suggestion's score. They add up to 1.
/// Suggestions with the same score go by the order of the language.
const TYPED_WORDS: f32 = 0.6;
const JOINED: f32 = 0.2;
const SPECIFIC: f32 = 0.2;

/// Finishes the time expression at the end of `query`, in English, as seen
/// today. Best first. See [`complete_as_of`] and [`Date::today`].
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
pub fn complete(query: &str) -> impl Iterator<Item = Completion> + '_ {
    Language::english().complete(query)
}

/// Finishes the time expression at the end of `query`, in English, as seen on
/// `today`. Best first. See [`Language::complete_as_of`].
pub fn complete_as_of(query: &str, today: Date) -> impl Iterator<Item = Completion> + '_ {
    Language::english().complete_as_of(query, today)
}

/// A way to finish the time expression at the end of a query, from
/// [`Language::complete`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Completion {
    replace: Range<usize>,
    text: String,
    clause: Clause,
    score: f32,
}

impl Completion {
    /// The bytes of the query this replaces: the expression as far as it has
    /// been typed, with any time it joins.
    #[must_use]
    pub fn replace(&self) -> Range<usize> {
        self.replace.clone()
    }

    /// The expression in full, as [`Phrase::text`](crate::Phrase::text) gives it
    /// once applied: "in summer", "may last year".
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// What the expression means.
    #[must_use]
    pub fn clause(&self) -> &Clause {
        &self.clause
    }

    /// A rough measure of how good the suggestion is, from 0 to 1. Only
    /// compare scores for the same query.
    #[must_use]
    pub fn score(&self) -> f32 {
        self.score
    }

    /// The query with this suggestion in place of what was typed.
    #[must_use]
    pub fn apply(&self, query: &str) -> String {
        let Range { start, end } = self.replace;
        format!("{}{}{}", &query[..start], self.text, &query[end..])
    }
}

impl Language {
    /// Suggests ways to finish the time expression at the end of `query`, as
    /// seen today. See [`Language::complete_as_of`] and [`Date::today`].
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    pub fn complete<'a>(&'a self, query: &'a str) -> impl Iterator<Item = Completion> + 'a {
        self.complete_as_of(query, Date::today())
    }

    /// Suggests ways to finish the time expression at the end of `query`, as
    /// seen on `today`, best first, for type-ahead.
    ///
    /// Anything the query ends with that could be the start of a phrase is
    /// completed, including one that ends in a space: "last " gives "last
    /// week". Phrases are suggested as they are written in the language, so
    /// "3 mo" and "3 " give "3 months ago" only if the language has that
    /// phrase. Every suggestion is read back as a time, so applying it to the
    /// query always gives a detection with the suggested clause.
    ///
    /// Suggestions are found as they are asked for, so `take(5)` is much
    /// cheaper than collecting them all. There are many weak ones for short
    /// input: use [`Completion::score`] to cut them off. Each meaning is
    /// suggested once.
    ///
    /// A large count is only suggested once its unit is being typed: "200 "
    /// gives nothing, "200 d" gives "200 days ago".
    ///
    /// A year is finished from two digits on, latest first, from `today`'s year
    /// back to 1900: "in 199" gives "in 1999" down to "in 1990".
    ///
    /// Nothing is suggested for an empty query, for a query that is a single
    /// letter (a number is fine), or after a space that follows nothing that
    /// starts a phrase. Phrases that need a number, day or year
    /// the query doesn't have any of yet are not suggested.
    ///
    /// ```
    /// use whenabouts::{Language, date};
    ///
    /// let en = Language::for_locale("en")?;
    ///
    /// let query = "pictures of cats in sum";
    /// let best = en.complete_as_of(query, date(2026, 10, 15)).next().unwrap();
    /// assert_eq!(best.text(), "in summer");
    /// assert_eq!(best.apply(query), "pictures of cats in summer");
    /// # Ok::<(), whenabouts::UnsupportedLocale>(())
    /// ```
    pub fn complete_as_of<'a>(
        &'a self,
        query: &'a str,
        today: Date,
    ) -> impl Iterator<Item = Completion> + 'a {
        Completions::new(self, query, today)
    }

    /// The time that ends the text at `end`, if there is one.
    fn detection_ending_at(&self, text: &str, end: usize) -> Option<Detection> {
        self.detect(text).pop().filter(|last| last.span.end == end)
    }
}

/// The suggestions for a query, best first, each read back only when it is
/// next in line.
///
/// Every candidate has a best score it could get, known before reading it back.
/// A suggestion is given out once it beats that for all the candidates left.
struct Completions<'a> {
    language: &'a Language,
    tail: Tail<'a>,
    /// Not read back yet. The one that could score best is last.
    pending: Vec<Candidate>,
    /// Read back, but a pending candidate might still beat them.
    ready: Vec<Ranked>,
    /// The meanings read back so far.
    seen: HashSet<Clause>,
}

/// Where a suggestion comes among those with the same score: its phrase's place
/// in the language, then its place among the ways to write that phrase.
type Place = (usize, usize);

/// A way to write a phrase that has not been read back yet.
struct Candidate {
    /// The token the phrase starts at.
    start: usize,
    /// The phrase, without what comes before it.
    text: String,
    place: Place,
    /// The score, apart from `JOINED`.
    base_score: f32,
}

impl Candidate {
    /// The best score it could get: it can only join a time if something comes before it.
    fn max_score(&self) -> f32 {
        let joined = if self.start > 0 { JOINED } else { 0.0 };
        self.base_score + joined
    }
}

/// A suggestion and its place.
struct Ranked {
    completion: Completion,
    place: Place,
}

impl<'a> Completions<'a> {
    fn new(language: &'a Language, query: &'a str, today: Date) -> Self {
        let mut completions = Completions {
            language,
            tail: Tail::new(query),
            pending: Vec::new(),
            ready: Vec::new(),
            seen: HashSet::new(),
        };
        completions.find_candidates(today);
        completions
    }

    /// Finds the phrases the end of the query could be the start of, the one that could score best last.
    fn find_candidates(&mut self, today: Date) {
        let Completions { language, tail, .. } = self;
        if tail.tokens.is_empty() || tail.typing_too_little() {
            return;
        }
        for start in tail.starts(language.longest_phrase()) {
            let typed = &tail.tokens[start..];
            let typing_first_word = !tail.finished && typed.len() == 1;
            // Phrases with the same meaning are the same suggestion, and the
            // first one is the full form: "september" before "sep". One that is
            // typed in full counts, so "summer" is not suggested as "summers".
            let mut meanings = HashSet::new();
            for (phrase_index, phrase) in
                language.phrases_beginning(&typed[0].text, typing_first_word)
            {
                let texts = phrase.complete(language, tail.query, typed, !tail.finished, today);
                if texts.is_empty() {
                    if let Some((len, clause)) = phrase.matches(language, &tail.tokens, start)
                        && len == typed.len()
                    {
                        meanings.insert(clause);
                    }
                    continue;
                }
                for (nth, text) in texts.into_iter().enumerate() {
                    // A word like "last" only counts next to another time.
                    let mut specific = true;
                    if let Some((_, clause)) = phrase.matches(language, &tokenize(&text), 0) {
                        // After "200 " the unit is a guess, so only likely ones are made.
                        if phrase.is_count(typed.len() - 1) && !clause.has_likely_count() {
                            continue;
                        }
                        specific = clause.is_specific();
                        if !meanings.insert(clause) {
                            continue;
                        }
                    }
                    let base_score = tail.base_score(start, specific);
                    self.pending.push(Candidate {
                        start,
                        text,
                        place: (phrase_index, nth),
                        base_score,
                    });
                }
            }
        }
        self.pending.sort_by(|a, b| {
            a.max_score()
                .total_cmp(&b.max_score())
                .then(b.place.cmp(&a.place))
        });
    }

    /// Reads a candidate back, and keeps it if it is a new meaning.
    fn read_back(&mut self, candidate: Candidate) {
        let Some(completion) = self.suggest(&candidate) else {
            return;
        };
        if self.seen.insert(completion.clause.clone()) {
            self.ready.push(Ranked {
                completion,
                place: candidate.place,
            });
        }
    }

    /// Reads the query with the candidate in place of what was typed from its
    /// start, to see what it means and how it would be annotated. Gives nothing
    /// if that doesn't make a time that ends the query, or leaves some of what
    /// was typed out of it.
    fn suggest(&self, candidate: &Candidate) -> Option<Completion> {
        let Candidate { start, text, .. } = candidate;
        let tail = &self.tail;
        let typed = tail.bytes_from(*start);
        let context = tail.context_before(*start);
        let read_text = format!("{}{text}", &tail.query[context..typed.start]);
        let read = self
            .language
            .detection_ending_at(&read_text, read_text.len())?;

        let from = context + read.span.start;
        if from > typed.start {
            return None;
        }
        let joined = if from < typed.start { JOINED } else { 0.0 };
        Some(Completion {
            replace: from..typed.end,
            text: read_text[read.span.start..].to_string(),
            clause: read.clause,
            score: candidate.base_score + joined,
        })
    }

    /// The ready suggestion to give out first.
    fn best_ready(&self) -> Option<usize> {
        (0..self.ready.len()).min_by(|&a, &b| {
            let (a, b) = (&self.ready[a], &self.ready[b]);
            b.completion
                .score
                .total_cmp(&a.completion.score)
                .then(a.place.cmp(&b.place))
        })
    }
}

impl Completions<'_> {
    /// Whether the ready suggestion `ready` comes before anything a candidate
    /// with this best score and place could turn into.
    fn comes_first(&self, ready: usize, possible: f32, place: Place) -> bool {
        let ready = &self.ready[ready];
        match ready.completion.score.total_cmp(&possible) {
            Ordering::Greater => true,
            Ordering::Equal => ready.place < place,
            Ordering::Less => false,
        }
    }
}

impl Iterator for Completions<'_> {
    type Item = Completion;

    fn next(&mut self) -> Option<Completion> {
        loop {
            let best = self.best_ready();
            let next = self
                .pending
                .last()
                .map(|candidate| (candidate.max_score(), candidate.place));
            match (best, next) {
                (Some(i), next)
                    if next
                        .is_none_or(|(possible, place)| self.comes_first(i, possible, place)) =>
                {
                    return Some(self.ready.swap_remove(i).completion);
                }
                (_, Some(_)) => {
                    let candidate = self.pending.pop()?;
                    self.read_back(candidate);
                }
                (_, None) => return None,
            }
        }
    }
}

/// The query as far as a phrase being typed could reach back.
struct Tail<'q> {
    query: &'q str,
    tokens: Vec<Token>,
    /// False while the last token is being typed, so it may be a word's start.
    finished: bool,
}

impl<'q> Tail<'q> {
    fn new(query: &'q str) -> Self {
        Tail {
            query,
            tokens: tokenize(query),
            finished: query.ends_with(char::is_whitespace),
        }
    }

    /// Whether the query is one letter, which is too little to guess from: "a"
    /// matches too much. A number is fine, as in "3". With words before it,
    /// like "last w", one letter is enough.
    fn typing_too_little(&self) -> bool {
        match self.tokens.as_slice() {
            [only] if !self.finished => {
                only.text.chars().count() < MIN_TYPED_CHARS
                    && !only.text.chars().all(char::is_numeric)
            }
            _ => false,
        }
    }

    /// The tokens a phrase being typed could start at: the start of a word,
    /// not the "0" in "2024-0".
    fn starts(&self, longest_phrase: usize) -> impl Iterator<Item = usize> + '_ {
        let end = self.tokens.len();
        (end.saturating_sub(longest_phrase)..end)
            .filter(|&i| i == 0 || self.tokens[i].span.start > self.tokens[i - 1].span.end)
    }

    /// The bytes from token `start` to the end of the last token.
    fn bytes_from(&self, start: usize) -> Range<usize> {
        self.tokens[start].span.start..self.tokens[self.tokens.len() - 1].span.end
    }

    /// Where to start reading to see what a phrase at token `start` joins.
    fn context_before(&self, start: usize) -> usize {
        self.tokens[start.saturating_sub(CONTEXT_TOKENS)].span.start
    }

    /// The score of a phrase from token `start`, apart from `JOINED`: how many
    /// of the typed words it uses, and whether it means something by itself.
    fn base_score(&self, start: usize, specific: bool) -> f32 {
        let extra_words = (self.tokens.len() - start).clamp(1, 3) - 1;
        let specific = if specific { SPECIFIC } else { 0.0 };
        TYPED_WORDS * extra_words as f32 / 2.0 + specific
    }
}
