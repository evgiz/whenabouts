//! Suggestions for finishing the time expression at the end of a query.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::ops::Range;

use crate::clause::Clause;
use crate::detect::Detection;
use crate::language::Language;
use crate::tokenize::{Token, tokenize};

/// How many tokens before a phrase are read along with it: enough for a time
/// it joins, the word between, and a preposition.
const CONTEXT_TOKENS: usize = 12;

/// How many characters a query that is a single word needs before it is completed, unless it is a number.
const MIN_TYPED_CHARS: usize = 2;

/// How much each thing counts towards a suggestion's score. They add up to 1.
/// Suggestions with the same score go by the order of the language.
const TYPED_WORDS: f32 = 0.6;
const JOINED: f32 = 0.2;
const SPECIFIC: f32 = 0.2;

/// Finishes the time expression at the end of `query`, in English. Best first.
/// See [`Language::complete`].
pub fn complete(query: &str) -> impl Iterator<Item = Completion> + '_ {
    Language::english().complete(query)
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
    /// been typed, with any preposition and time it joins.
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
    /// Suggests ways to finish the time expression at the end of `query`, best
    /// first, for type-ahead.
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
    /// Nothing is suggested for an empty query, for a query that is a single
    /// letter (a number is fine), or after a space that follows nothing that
    /// starts a phrase. Phrases that need a number, day or year
    /// the query doesn't have yet are not suggested.
    ///
    /// ```
    /// let en = whenabouts::Language::for_locale("en")?;
    ///
    /// let query = "pictures of cats in sum";
    /// let best = en.complete(query).next().unwrap();
    /// assert_eq!(best.text(), "in summer");
    /// assert_eq!(best.apply(query), "pictures of cats in summer");
    /// # Ok::<(), whenabouts::UnsupportedLocale>(())
    /// ```
    pub fn complete<'a>(&'a self, query: &'a str) -> impl Iterator<Item = Completion> + 'a {
        Completions::new(self, query)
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

/// A way to write a phrase that has not been read back yet.
struct Candidate {
    /// The token the phrase starts at.
    start: usize,
    /// The phrase, without what comes before it.
    text: String,
    phrase_index: usize,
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

/// A suggestion and where its phrase is in the language.
struct Ranked {
    completion: Completion,
    phrase_index: usize,
}

impl<'a> Completions<'a> {
    fn new(language: &'a Language, query: &'a str) -> Self {
        let mut completions = Completions {
            language,
            tail: Tail::new(query),
            pending: Vec::new(),
            ready: Vec::new(),
            seen: HashSet::new(),
        };
        completions.find_candidates();
        completions
    }

    /// Finds the phrases the end of the query could be the start of, the one that could score best last.
    fn find_candidates(&mut self) {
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
                // A phrase that starts with a preposition, like "from may", is not
                // suggested for the preposition alone: it says nothing about the time.
                if typed.len() == 1
                    && phrase
                        .first_word()
                        .is_some_and(|word| language.starts_preposition(word))
                {
                    continue;
                }
                let Some(text) = phrase.complete(language, tail.query, typed, !tail.finished)
                else {
                    if let Some((len, clause)) = phrase.matches(language, &tail.tokens, start)
                        && len == typed.len()
                    {
                        meanings.insert(clause);
                    }
                    continue;
                };
                // A word like "last" only counts next to another time.
                let mut specific = true;
                if let Some((_, clause)) = phrase.matches(language, &tokenize(&text), 0) {
                    specific = clause.is_specific();
                    if !meanings.insert(clause) {
                        continue;
                    }
                }
                let base_score = tail.base_score(start, specific);
                self.pending.push(Candidate {
                    start,
                    text,
                    phrase_index,
                    base_score,
                });
            }
        }
        self.pending.sort_by(|a, b| {
            a.max_score()
                .total_cmp(&b.max_score())
                .then(b.phrase_index.cmp(&a.phrase_index))
                .then_with(|| b.text.cmp(&a.text))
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
                phrase_index: candidate.phrase_index,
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
                .then(a.phrase_index.cmp(&b.phrase_index))
                .then_with(|| a.completion.text.cmp(&b.completion.text))
        })
    }
}

impl Completions<'_> {
    /// Whether the ready suggestion `ready` comes before anything a candidate
    /// with this best score and place in the language could turn into.
    fn comes_first(&self, ready: usize, possible: f32, phrase_index: usize) -> bool {
        let ready = &self.ready[ready];
        match ready.completion.score.total_cmp(&possible) {
            Ordering::Greater => true,
            Ordering::Equal => ready.phrase_index < phrase_index,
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
                .map(|candidate| (candidate.max_score(), candidate.phrase_index));
            match (best, next) {
                (Some(i), next)
                    if next
                        .is_none_or(|(possible, index)| self.comes_first(i, possible, index)) =>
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
