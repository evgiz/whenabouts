//! Language files: the words and phrases of a language, and what they mean.
//! The format is documented on [`Language::from_toml`].

use std::collections::HashMap;
use std::fmt;
use std::sync::LazyLock;

use crate::clause::{Unit, Weekday};
use crate::parsed::UnsupportedLocale;
use crate::phrase::Phrase;
use crate::tokenize::tokenize;

/// The words and phrases of a language, to find time expressions in queries
/// with [`Language::parse`].
///
/// Use a bundled language with [`Language::for_locale`], add your own phrases
/// to it with [`Language::extend`], or write a whole language with
/// [`Language::from_toml`].
#[derive(Clone)]
pub struct Language {
    /// Words that may come before a time, like "i" in "i mai", each as its tokens.
    pub(crate) prepositions: Vec<Vec<String>>,
    /// Words allowed between two times that belong together, like "i" in "mai i 2020".
    pub(crate) joiners: Vec<String>,
    phrases: Vec<Phrase>,
    /// The phrases that may match from a word, by index, in order.
    by_first_word: HashMap<String, Vec<usize>>,
    /// The phrases that start with a slot, which may match from any word.
    slot_first: Vec<usize>,
    /// The most words in a phrase.
    longest_phrase: usize,
    numbers: HashMap<String, u32>,
    units: HashMap<String, Unit>,
    /// The day weeks back from now start on, like "last week".
    week_start: Weekday,
}

/// The language file, as written. Tables keep their order, so later phrases
/// win ties the same way every time.
struct File {
    week_start: Option<String>,
    prepositions: Vec<String>,
    joiners: Vec<String>,
    numbers: Vec<(String, u32)>,
    units: Vec<(String, String)>,
    phrases: Vec<(String, String)>,
    partial: Vec<(String, String)>,
}

/// A mistake in a language file, from [`Language::from_toml`] or
/// [`Language::extend`], like `phrase "jul": invalid clause part: "month(13)"`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanguageError {
    message: String,
}

impl Language {
    /// The bundled language for a locale like `"nb"`, `"nb-NO"` or `"nb_NO"`.
    ///
    /// ```
    /// use whenabouts::Language;
    ///
    /// let nb = Language::for_locale("nb-NO")?;
    /// assert_eq!(nb.parse("bilder fra i fjor").rest(), "bilder");
    ///
    /// assert!(Language::for_locale("xx").is_err());
    /// # Ok::<(), whenabouts::UnsupportedLocale>(())
    /// ```
    pub fn for_locale(locale: &str) -> Result<&'static Language, UnsupportedLocale> {
        let language = locale.split(['-', '_']).next().unwrap_or("").to_lowercase();
        match language.as_str() {
            "nb" | "no" => Ok(&NB),
            "en" => Ok(&EN),
            _ => Err(UnsupportedLocale::new(locale)),
        }
    }

    /// The bundled English, used by [`parse`](crate::parse).
    pub(crate) fn english() -> &'static Language {
        &EN
    }

    /// Reads a language file.
    ///
    /// ```toml
    /// week_start = "mon"                # the day weeks start on, for "forrige uke"; mon by default
    /// prepositions = ["i", "i løpet av"] # may come before a time: "i mai", "i løpet av 2019"
    /// joiners = ["i", ","]              # allowed between two times that belong together: "mai i 2020"
    ///
    /// [numbers]                         # words read by the <n> slot
    /// "{en,ett}" = 1
    ///
    /// [units]                           # words read by the <unit> slot: day, week, month or year
    /// "uke{,n,a}" = "week"
    ///
    /// [phrases]                         # pattern = clause
    /// "jul{,en,a}" = "date(12-24..12-26)"
    /// "for <n> <unit> siden" = "ago(<unit>, <n>)"
    ///
    /// [partial]                         # only counts next to another time: "mai" in "mai 2020"
    /// "mai" = "month(5)"
    /// ```
    ///
    /// Every section may be left out. In patterns, `jul{,en,a}` means "jul",
    /// "julen" and "jula", and the slots are `<n>`, `<day>`, `<month>`, `<year>`,
    /// `<yy>` (two-digit year) and `<unit>`. Clauses are written
    /// `<period> from <anchor>`; see [`Clause`](crate::Clause).
    ///
    /// [`Language::complete`] suggests phrases as they are written here. When
    /// several phrases mean the same, the first one is suggested, so list
    /// `february` before `feb`. A `<unit>` slot is read but never written, so
    /// to suggest "3 days ago", write that phrase out: `"<n> days ago"`.
    ///
    /// ```
    /// use whenabouts::Language;
    ///
    /// let mini = Language::from_toml(r#"
    ///     prepositions = ["in"]
    ///     [phrases]
    ///     "{christmas,xmas}" = "date(12-25)"
    ///     "<year>" = "year(<year>)"
    /// "#)?;
    /// let parsed = mini.parse("presents in xmas 2019");
    /// assert_eq!(parsed.phrases()[0].clause().to_string(), "date(12-25) from year(2019)");
    /// # Ok::<(), whenabouts::LanguageError>(())
    /// ```
    pub fn from_toml(source: &str) -> Result<Language, LanguageError> {
        Language::empty().extend(source)
    }

    /// This language with a language file added, like your own phrases on top
    /// of a bundled language. Added phrases win over existing ones that match
    /// as much. The file is written as for [`Language::from_toml`].
    ///
    /// ```
    /// use whenabouts::Language;
    ///
    /// let custom = Language::for_locale("nb").unwrap().extend(r#"
    ///     [phrases]
    ///     "hyttetur{,en}" = "month(7)"
    /// "#)?;
    ///
    /// let parsed = custom.parse("bilder fra hytteturen i fjor");
    /// assert_eq!(parsed.phrases()[0].clause().to_string(), "month(7) from ago(year, 1)");
    /// # Ok::<(), whenabouts::LanguageError>(())
    /// ```
    pub fn extend(&self, source: &str) -> Result<Language, LanguageError> {
        let file = File::read(source)?;
        let mut language = self.clone();
        language.add(file)?;
        Ok(language)
    }

    /// A language without any words.
    fn empty() -> Language {
        Language {
            prepositions: Vec::new(),
            joiners: Vec::new(),
            phrases: Vec::new(),
            by_first_word: HashMap::new(),
            slot_first: Vec::new(),
            longest_phrase: 0,
            numbers: HashMap::new(),
            units: HashMap::new(),
            week_start: Weekday::Mon,
        }
    }

    /// Adds the contents of a language file.
    fn add(&mut self, file: File) -> Result<(), LanguageError> {
        if let Some(start) = file.week_start {
            self.week_start = Weekday::from_name(&start).ok_or_else(|| {
                LanguageError::new(format!("week_start: unknown weekday {start:?}"))
            })?;
        }
        let prepositions = file.prepositions.iter().map(|words| {
            let tokens: Vec<_> = tokenize(words)
                .into_iter()
                .map(|token| token.text)
                .collect();
            (!tokens.is_empty())
                .then_some(tokens)
                .ok_or_else(|| LanguageError::new(format!("preposition {words:?}: empty")))
        });
        self.prepositions
            .extend(prepositions.collect::<Result<Vec<_>, _>>()?);
        self.joiners.extend(file.joiners);

        for (section, partial) in [(file.phrases, false), (file.partial, true)] {
            for (written, clause) in section {
                let error =
                    |error: String| LanguageError::new(format!("phrase {written:?}: {error}"));
                for form in expand(&written)? {
                    self.phrases
                        .push(Phrase::new(form, &clause, partial).map_err(error)?);
                }
            }
        }

        for (words, unit) in file.units {
            let unit = Unit::from_name(&unit).ok_or_else(|| {
                LanguageError::new(format!("unit {words:?}: unknown unit {unit:?}"))
            })?;
            for word in expand(&words)? {
                self.units.insert(word, unit);
            }
        }

        for (words, n) in file.numbers {
            for word in expand(&words)? {
                self.numbers.insert(word, n);
            }
        }
        self.index_phrases();
        Ok(())
    }

    /// Indexes the phrases by their first word, so a query only tries the
    /// ones that may match.
    fn index_phrases(&mut self) {
        self.by_first_word.clear();
        self.slot_first.clear();
        self.longest_phrase = self.phrases.iter().map(Phrase::len).max().unwrap_or(0);
        for (i, phrase) in self.phrases.iter().enumerate() {
            match phrase.first_word() {
                Some(text) => self
                    .by_first_word
                    .entry(text.to_string())
                    .or_default()
                    .push(i),
                None => self.slot_first.push(i),
            }
        }
        // Words a slot can read also try the phrases that start with a slot.
        for word in self.numbers.keys().chain(self.units.keys()) {
            self.by_first_word.entry(word.clone()).or_default();
        }
        for (word, indexes) in &mut self.by_first_word {
            if is_digits(word) || self.numbers.contains_key(word) || self.units.contains_key(word) {
                indexes.extend(&self.slot_first);
                indexes.sort_unstable();
            }
        }
    }

    /// The phrases that may match from `word`, in order.
    pub(crate) fn phrases_from(&self, word: &str) -> impl Iterator<Item = &Phrase> {
        self.indexes_from(word).iter().map(|&i| &self.phrases[i])
    }

    fn indexes_from(&self, word: &str) -> &[usize] {
        match self.by_first_word.get(word) {
            Some(indexes) => indexes,
            None if is_digits(word) => &self.slot_first,
            None => &[],
        }
    }

    /// The phrases that a query ending in `word` may be the start of, in
    /// order, with their place in the language. While `typing` the word, it may
    /// be just the start of a word.
    pub(crate) fn phrases_beginning(&self, word: &str, typing: bool) -> Vec<(usize, &Phrase)> {
        let mut indexes: Vec<usize> = if typing {
            self.by_first_word
                .iter()
                .filter(|(first, _)| first.starts_with(word))
                .flat_map(|(_, indexes)| indexes.iter().copied())
                .chain(self.slot_first.iter().copied())
                .collect()
        } else {
            self.indexes_from(word).to_vec()
        };
        indexes.sort_unstable();
        indexes.dedup();
        indexes.into_iter().map(|i| (i, &self.phrases[i])).collect()
    }

    /// Whether `word` starts one of the language's prepositions, like "in".
    pub(crate) fn starts_preposition(&self, word: &str) -> bool {
        self.prepositions
            .iter()
            .any(|preposition| preposition.first().is_some_and(|first| first == word))
    }

    /// The most words in a phrase.
    pub(crate) fn longest_phrase(&self) -> usize {
        self.longest_phrase
    }

    pub(crate) fn week_start(&self) -> Weekday {
        self.week_start
    }

    /// The value of a number word like "three".
    pub(crate) fn number(&self, word: &str) -> Option<u32> {
        self.numbers.get(word).copied()
    }

    pub(crate) fn unit(&self, word: &str) -> Option<Unit> {
        self.units.get(word).copied()
    }
}

impl File {
    /// Reads the file. Sections it doesn't know are left alone.
    fn read(source: &str) -> Result<File, LanguageError> {
        let table: toml::Table = source
            .parse()
            .map_err(|error: toml::de::Error| LanguageError::new(error.to_string()))?;
        let text = |value: &toml::Value| value.as_str().map(str::to_string);
        let count = |value: &toml::Value| value.as_integer().and_then(|n| u32::try_from(n).ok());
        Ok(File {
            week_start: table
                .get("week_start")
                .map(|value| text(value).ok_or_else(|| wrong_type("week_start", "a string", value)))
                .transpose()?,
            prepositions: list(&table, "prepositions")?,
            joiners: list(&table, "joiners")?,
            numbers: section(&table, "numbers", "a whole number", count)?,
            units: section(&table, "units", "a string", text)?,
            phrases: section(&table, "phrases", "a string", text)?,
            partial: section(&table, "partial", "a string", text)?,
        })
    }
}

/// A list of strings, or an empty one if it's left out.
fn list(table: &toml::Table, key: &str) -> Result<Vec<String>, LanguageError> {
    let Some(value) = table.get(key) else {
        return Ok(Vec::new());
    };
    let items = value
        .as_array()
        .ok_or_else(|| wrong_type(key, "a list", value))?;
    items
        .iter()
        .map(|item| {
            item.as_str()
                .map(str::to_string)
                .ok_or_else(|| wrong_type(key, "a list of strings", item))
        })
        .collect()
}

/// The entries of a table, in order, or none if it's left out.
fn section<T>(
    table: &toml::Table,
    key: &str,
    expected: &str,
    read: impl Fn(&toml::Value) -> Option<T>,
) -> Result<Vec<(String, T)>, LanguageError> {
    let Some(value) = table.get(key) else {
        return Ok(Vec::new());
    };
    let entries = value
        .as_table()
        .ok_or_else(|| wrong_type(key, "a table", value))?;
    entries
        .iter()
        .map(|(name, value)| {
            let read = read(value)
                .ok_or_else(|| wrong_type(&format!("{key} {name:?}"), expected, value))?;
            Ok((name.clone(), read))
        })
        .collect()
}

fn wrong_type(key: &str, expected: &str, value: &toml::Value) -> LanguageError {
    LanguageError::new(format!(
        "{key}: expected {expected}, found {}",
        value.type_str()
    ))
}

static EN: LazyLock<Language> =
    LazyLock::new(|| bundled("en", include_str!("../languages/en.toml")));
static NB: LazyLock<Language> =
    LazyLock::new(|| bundled("nb", include_str!("../languages/nb.toml")));

/// Reads a language file that comes with the library. Mistakes in it are bugs,
/// and the tests catch them.
fn bundled(name: &str, source: &str) -> Language {
    Language::from_toml(source).unwrap_or_else(|error| panic!("languages/{name}.toml: {error}"))
}

impl LanguageError {
    fn new(message: String) -> LanguageError {
        LanguageError { message }
    }
}

impl fmt::Display for LanguageError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for LanguageError {}

impl fmt::Debug for Language {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_struct("Language").finish_non_exhaustive()
    }
}

fn is_digits(text: &str) -> bool {
    text.bytes().all(|byte| byte.is_ascii_digit())
}

/// Expands word forms: `jul{,en,a}` → `jul`, `julen`, `jula`.
fn expand(text: &str) -> Result<Vec<String>, LanguageError> {
    let Some(open) = text.find('{') else {
        return Ok(vec![text.to_string()]);
    };
    let close = text[open..]
        .find('}')
        .ok_or_else(|| LanguageError::new(format!("missing '}}' in {text:?}")))?;
    let (before, after) = (&text[..open], &text[open + close + 1..]);

    let mut expanded = Vec::new();
    for form in text[open + 1..open + close].split(',') {
        expanded.extend(expand(&format!("{before}{form}{after}"))?);
    }
    Ok(expanded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_word_forms() {
        assert_eq!(expand("jul{,en,a}").unwrap(), ["jul", "julen", "jula"]);
        assert_eq!(
            expand("{jul,påske}{,n}").unwrap(),
            ["jul", "juln", "påske", "påsken"]
        );
    }

    #[test]
    fn reads_a_language_file() {
        let language = Language::from_toml(
            r#"
            [phrases]
            "hyttetur{,en}" = "month(7)"
        "#,
        )
        .unwrap();
        assert_eq!(language.detect("bilder fra hytteturen").len(), 1);
    }

    #[test]
    fn added_phrases_win() {
        let nb = Language::for_locale("nb").unwrap();
        let custom = nb.extend("[phrases]\n\"jul\" = \"month(12)\"").unwrap();
        assert_eq!(nb.detect("jul")[0].clause.to_string(), "date(12-24..12-26)");
        assert_eq!(custom.detect("jul")[0].clause.to_string(), "month(12)");
    }

    #[test]
    fn extends_every_section() {
        let nb = Language::for_locale("nb").unwrap();
        let custom = nb
            .extend(
                r#"
                prepositions = ["etter"]
                joiners = ["og"]

                [numbers]
                "dusin" = 12

                [units]
                "yr" = "year"

                [phrases]
                "for <n> <unit> sidan" = "ago(<unit>, <n>)"

                [partial]
                "sommarn" = "month(6..8)"
                "#,
            )
            .unwrap();

        for (query, expected) in [
            ("etter jul", Some(("etter jul", "date(12-24..12-26)"))),
            (
                "juni og 2020",
                Some(("juni og 2020", "month(6) from year(2020)")),
            ),
            (
                "for dusin yr sidan",
                Some(("for dusin yr sidan", "ago(year, 12)")),
            ),
            (
                "sommarn 2020",
                Some(("sommarn 2020", "month(6..8) from year(2020)")),
            ),
            ("sommarn", None),
        ] {
            let found = custom.detect(query);
            let actual = found
                .first()
                .map(|found| (&query[found.span.clone()], found.clause.to_string()));
            let expected = expected.map(|(text, clause)| (text, clause.to_string()));
            if expected.is_some() {
                assert_ne!(nb.detect(query), found, "needs the extension: {query}");
            }
            assert_eq!(actual, expected, "{query}");
        }
    }

    #[test]
    fn reports_mistakes() {
        for (source, message) in [
            ("[phrases", "unclosed table"),
            (
                "[phrases]\n\"jul\" = \"month(13)\"",
                "phrase \"jul\": invalid clause part: \"month(13)\"",
            ),
            (
                "[phrases]\n\"{,}\" = \"month(5)\"",
                "phrase \"{,}\": empty pattern",
            ),
            (
                "[phrases]\n\"for <x> siden\" = \"month(5)\"",
                "phrase \"for <x> siden\": invalid slot in \"for <x> siden\"",
            ),
            (
                "[phrases]\n\"jul{en\" = \"month(5)\"",
                "missing '}' in \"jul{en\"",
            ),
            (
                "[units]\n\"tiår\" = \"decade\"",
                "unit \"tiår\": unknown unit \"decade\"",
            ),
            (
                "[phrases]\n\"jul\" = 5",
                "phrases \"jul\": expected a string, found integer",
            ),
            (
                "[numbers]\n\"en\" = -1",
                "numbers \"en\": expected a whole number, found integer",
            ),
            (
                "prepositions = \"i\"",
                "prepositions: expected a list, found string",
            ),
            ("phrases = 3", "phrases: expected a table, found integer"),
        ] {
            let error = Language::from_toml(source).unwrap_err().to_string();
            assert!(error.contains(message), "{source:?}: {error}");
        }
    }

    #[test]
    fn reads_the_week_start() {
        let sunday = Language::from_toml(
            r#"
            week_start = "sun"
            [phrases]
            "last week" = "ago(week, 1)"
        "#,
        )
        .unwrap();
        assert_eq!(
            sunday.detect("last week")[0].clause.to_string(),
            "ago(week(sun), 1)"
        );
        assert!(Language::from_toml("week_start = \"funday\"").is_err());
    }

    #[test]
    fn loads_bundled_languages() {
        assert!(Language::for_locale("nb").is_ok());
        assert!(Language::for_locale("nb-NO").is_ok());
        assert!(Language::for_locale("xx").is_err());
    }
}
