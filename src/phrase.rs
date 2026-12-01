//! Phrases: patterns of words and slots that mean a clause, matched against a
//! query whole, or as far as it has been typed.

use std::ops::Range;

use crate::clause::{Clause, ParseClauseError};
use crate::date::{self, Date};
use crate::language::Language;
use crate::tokenize::{Token, tokenize};

/// A phrase of words and slots, and the clause it means.
#[derive(Clone)]
pub(crate) struct Phrase {
    words: Vec<Word>,
    /// The pattern as written, like "new year's", for suggesting it.
    display: String,
    /// Where each word is in `display`.
    spans: Vec<Range<usize>>,
    meaning: Meaning,
    /// Only counts next to another time.
    pub(crate) partial: bool,
}

/// What a phrase means.
#[derive(Clone)]
enum Meaning {
    /// A phrase without slots always means the same.
    Fixed(Clause),
    /// A clause with `<slots>`, filled in from the query.
    Slots(String),
}

/// A word of a phrase: fixed text, or a slot that reads a value.
#[derive(Clone)]
enum Word {
    Text(String),
    Slot(Slot),
}

/// A placeholder in a pattern, written `<name>`.
#[derive(Clone, Copy, PartialEq)]
enum Slot {
    /// A count, as digits or a word: "3", "tre".
    N,
    Day,
    Month,
    Year,
    /// A two-digit year: "23" → 2023, "95" → 1995.
    ShortYear,
    Unit,
}

impl Phrase {
    /// Reads one form of a pattern, like `jul` or `<n> <unit> ago`, that means `clause`.
    pub(crate) fn new(form: String, clause: &str, partial: bool) -> Result<Phrase, String> {
        let (words, spans) = parse_words(&form)?;
        let filled = fill(clause, &example_values()).map_err(|e| e.to_string())?;
        let has_slots = words.iter().any(|word| matches!(word, Word::Slot(_)));
        let meaning = if has_slots {
            Meaning::Slots(clause.to_string())
        } else {
            Meaning::Fixed(filled)
        };
        Ok(Phrase {
            words,
            display: form,
            spans,
            meaning,
            partial,
        })
    }

    /// The number of words and slots.
    pub(crate) fn len(&self) -> usize {
        self.words.len()
    }

    /// The first word, unless the phrase starts with a slot.
    pub(crate) fn first_word(&self) -> Option<&str> {
        match &self.words[0] {
            Word::Text(text) => Some(text),
            Word::Slot(_) => None,
        }
    }

    /// Matches the phrase against the tokens at `start`.
    /// Returns the number of tokens matched and the clause.
    pub(crate) fn matches(
        &self,
        language: &Language,
        tokens: &[Token],
        start: usize,
    ) -> Option<(usize, Clause)> {
        let mut values = Vec::new();
        for (i, word) in self.words.iter().enumerate() {
            let token = tokens.get(start + i)?;
            match word {
                Word::Text(text) if *text == token.text => {}
                Word::Text(_) => return None,
                Word::Slot(slot) => values.push((*slot, slot.read(language, &token.text)?)),
            }
        }
        let clause = match &self.meaning {
            Meaning::Fixed(clause) => clause.clone(),
            Meaning::Slots(clause) => fill(clause, &values)
                .ok()
                .filter(Clause::has_sensible_count)?,
        };
        Some((
            self.words.len(),
            clause.with_week_start(language.week_start()),
        ))
    }

    /// Whether the word at `index` is a count.
    pub(crate) fn is_count(&self, index: usize) -> bool {
        matches!(self.words.get(index), Some(Word::Slot(Slot::N)))
    }

    /// The ways to write this phrase in full, best first, if the `typed`
    /// tokens are its beginning, with the slots as the query has them.
    /// `unfinished` is true while the last token is still being typed, so it
    /// only has to be the start of a word, or of what a slot can be finished
    /// as.
    ///
    /// Gives nothing if the phrase is already typed in full, if it needs a
    /// number, day, year or unit the query doesn't have, or if it would only
    /// add a suffix to a slot, like the "th" in "17th".
    pub(crate) fn complete(
        &self,
        language: &Language,
        query: &str,
        typed: &[Token],
        unfinished: bool,
        today: Date,
    ) -> Vec<String> {
        if unfinished
            && let Some((last, before)) = typed.split_last()
            && let Some(Word::Slot(slot)) = self.words.get(before.len())
        {
            let values = slot.finish(&last.text, today);
            if !values.is_empty() {
                if !self.continues(language, before, false) {
                    return Vec::new();
                }
                return values
                    .iter()
                    .filter_map(|value| self.write(query, before, Some(value)))
                    .collect();
            }
        }
        self.continues(language, typed, unfinished)
            .then(|| self.write(query, typed, None))
            .flatten()
            .into_iter()
            .collect()
    }

    /// Whether the typed tokens are the beginning of this phrase, with
    /// something left to type.
    fn continues(&self, language: &Language, typed: &[Token], unfinished: bool) -> bool {
        if typed.len() > self.words.len() {
            return false;
        }
        let mut left_to_type = typed.len() < self.words.len();
        for (i, (word, token)) in self.words.iter().zip(typed).enumerate() {
            let typing = unfinished && i + 1 == typed.len();
            match word {
                Word::Text(text) if typing => {
                    if !text.starts_with(&token.text) {
                        return false;
                    }
                    left_to_type |= *text != token.text;
                }
                Word::Text(text) => {
                    if *text != token.text {
                        return false;
                    }
                }
                Word::Slot(slot) => {
                    if slot.read(language, &token.text).is_none() {
                        return false;
                    }
                }
            }
        }
        left_to_type && !self.glued_to_slot(typed.len())
    }

    /// Whether the word at `next` is written right after a slot, like the "th" in "17th".
    fn glued_to_slot(&self, next: usize) -> bool {
        next > 0
            && next < self.words.len()
            && matches!(self.words[next - 1], Word::Slot(_))
            && self.spans[next - 1].end == self.spans[next].start
    }

    /// The phrase as written, with the slots from the query, and `next` in a
    /// slot right after what was typed. Gives nothing if a slot is left empty.
    fn write(&self, query: &str, typed: &[Token], next: Option<&str>) -> Option<String> {
        let mut text = String::new();
        for (i, (word, span)) in self.words.iter().zip(&self.spans).enumerate() {
            if i > 0 {
                text.push_str(&self.display[self.spans[i - 1].end..span.start]);
            }
            match word {
                Word::Text(_) => text.push_str(&self.display[span.clone()]),
                Word::Slot(_) => match typed.get(i) {
                    Some(token) => text.push_str(&query[token.span.clone()]),
                    None => text.push_str(next.filter(|_| i == typed.len())?),
                },
            }
        }
        Some(text)
    }
}

/// Fills the slot values into a clause, e.g. `ago(<unit>, <n>)` → `ago(year, 3)`.
fn fill(clause: &str, values: &[(Slot, String)]) -> Result<Clause, ParseClauseError> {
    let mut clause = clause.to_string();
    for (slot, value) in values {
        clause = clause.replace(&format!("<{}>", slot.name()), value);
    }
    clause.parse()
}

impl Slot {
    fn name(self) -> &'static str {
        match self {
            Slot::N => "n",
            Slot::Day => "day",
            Slot::Month => "month",
            Slot::Year => "year",
            Slot::ShortYear => "yy",
            Slot::Unit => "unit",
        }
    }

    fn from_name(name: &str) -> Option<Slot> {
        use Slot::*;
        [N, Day, Month, Year, ShortYear, Unit]
            .into_iter()
            .find(|slot| slot.name() == name)
    }

    /// What this slot could be when only `typed` of it is, best first. Only
    /// years are finished, from two digits on: "199" could be 1999 down to 1990.
    fn finish(self, typed: &str, today: Date) -> Vec<String> {
        if self != Slot::Year || !(2..4).contains(&typed.len()) {
            return Vec::new();
        }
        (date::FIRST.year()..=today.year())
            .rev()
            .map(|year| year.to_string())
            .filter(|year| year.starts_with(typed))
            .collect()
    }

    /// Reads a token into this slot, if it fits.
    fn read(self, language: &Language, text: &str) -> Option<String> {
        let digits = || -> Option<u32> {
            text.chars()
                .all(|c| c.is_ascii_digit())
                .then(|| text.parse().ok())?
        };
        let value = match self {
            Slot::N => digits()
                .or_else(|| language.number(text))
                .filter(|&n| n >= 1)?,
            Slot::Day => digits().filter(|_| text.len() <= 2)?,
            Slot::Month => digits().filter(|_| text.len() <= 2)?,
            Slot::Year => {
                let years = date::FIRST.year() as u32..=date::LAST.year() as u32;
                digits().filter(|n| text.len() == 4 && years.contains(n))?
            }
            Slot::ShortYear => match digits().filter(|_| text.len() == 2)? {
                n @ 0..70 => 2000 + n,
                n => 1900 + n,
            },
            Slot::Unit => return language.unit(text).map(|unit| unit.name().to_string()),
        };
        Some(value.to_string())
    }
}

/// Values used to check that every phrase in a file gives a valid clause.
fn example_values() -> Vec<(Slot, String)> {
    [
        (Slot::N, "1"),
        (Slot::Day, "1"),
        (Slot::Month, "1"),
        (Slot::Year, "2000"),
        (Slot::ShortYear, "2000"),
        (Slot::Unit, "year"),
    ]
    .into_iter()
    .map(|(slot, value)| (slot, value.to_string()))
    .collect()
}

/// Splits a pattern into words and `<slots>`, each with its byte range in the pattern.
fn parse_words(pattern: &str) -> Result<(Vec<Word>, Vec<Range<usize>>), String> {
    let tokens = tokenize(pattern);
    if tokens.is_empty() {
        return Err("empty pattern".to_string());
    }
    let mut words = Vec::new();
    let mut spans = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        if tokens[i].text == "<" {
            let slot = tokens
                .get(i + 1)
                .and_then(|name| Slot::from_name(&name.text))
                .filter(|_| tokens.get(i + 2).is_some_and(|close| close.text == ">"))
                .ok_or_else(|| format!("invalid slot in {pattern:?}"))?;
            words.push(Word::Slot(slot));
            spans.push(tokens[i].span.start..tokens[i + 2].span.end);
            i += 3;
        } else {
            words.push(Word::Text(tokens[i].text.clone()));
            spans.push(tokens[i].span.clone());
            i += 1;
        }
    }
    Ok((words, spans))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_two_digit_years() {
        let language = Language::for_locale("nb").unwrap();
        assert_eq!(
            Slot::ShortYear.read(language, "23").as_deref(),
            Some("2023")
        );
        assert_eq!(
            Slot::ShortYear.read(language, "95").as_deref(),
            Some("1995")
        );
        assert_eq!(Slot::ShortYear.read(language, "2023"), None);
    }
}
