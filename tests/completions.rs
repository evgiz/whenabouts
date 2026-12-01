//! Behaviour of completions that is not about which suggestions a query gets.
//! Those examples are in `tests/completion_cases/`.

use std::collections::BTreeMap;
use std::fs;

use whenabouts::{Completion, Language, date};

/// Every suggestion for `query`, in English.
fn all(query: &str) -> Vec<Completion> {
    whenabouts::complete(query).collect()
}

#[test]
fn replaces_what_was_typed() {
    let query = "Pictures in SUM";
    let best = &all(query)[0];
    assert_eq!(best.replace(), 9..15);
    assert_eq!(best.text(), "in summer");
    assert_eq!(best.apply(query), "Pictures in summer");
}

#[test]
fn gives_the_best_first_without_the_rest() {
    for query in ["th", "3 ", "easter m", "photos from last w"] {
        let first_three: Vec<_> = whenabouts::complete(query).take(3).collect();
        assert_eq!(
            first_three,
            all(query)[..3.min(all(query).len())],
            "{query:?}"
        );
    }
}

#[test]
fn best_first() {
    let completions = all("easter m");
    let scores: Vec<_> = completions.iter().map(|c| c.score()).collect();
    assert!(scores.windows(2).all(|pair| pair[0] >= pair[1]));
    assert!((0.0..=1.0).contains(&scores[0]));
}

#[test]
fn completes_with_added_phrases() {
    let custom = Language::for_locale("en")
        .unwrap()
        .extend(
            r#"
        [phrases]
        "winter holiday{,s}" = "week(8..9)"
        "#,
        )
        .unwrap();
    let query = "pictures from the winter hol";
    let best = &custom.complete(query).next().unwrap();
    assert_eq!(best.apply(query), "pictures from the winter holiday");
}

#[test]
fn reads_only_the_end_of_a_long_query() {
    let long = "a very long search about many things ".repeat(200);
    let query = format!("{long}photos from last w");
    let best = &all(&query)[0];
    assert_eq!(best.text(), "from last week");
    assert_eq!(best.apply(&query), format!("{long}photos from last week"));
}

#[test]
fn never_writes_a_unit_slot() {
    // "<unit>" is read but not written, so a phrase with one isn't suggested.
    let custom = Language::from_toml(
        r#"
        [units]
        "day{,s}" = "day"
        [phrases]
        "<n> <unit> ago" = "ago(<unit>, <n>)"
        "#,
    )
    .unwrap();
    assert_eq!(custom.complete("3 ").count(), 0);
    // Once it is typed, the rest is completed.
    let query = "3 days a";
    assert_eq!(
        custom.complete(query).next().unwrap().apply(query),
        "3 days ago"
    );
}

#[test]
fn every_suggestion_reads_back() {
    let today = date(2026, 10, 15);
    let mut checked = 0;
    for locale in ["en", "nb"] {
        let language = Language::for_locale(locale).unwrap();
        let path = format!("{}/tests/cases/{locale}.toml", env!("CARGO_MANIFEST_DIR"));
        let sections: BTreeMap<String, BTreeMap<String, toml::Value>> =
            toml::from_str(&fs::read_to_string(path).unwrap()).unwrap();

        for query in sections.values().flat_map(BTreeMap::keys) {
            for end in query.char_indices().map(|(i, _)| i).chain([query.len()]) {
                let beginning = &query[..end];
                for completion in language
                    .complete_as_of(beginning, today)
                    .collect::<Vec<_>>()
                {
                    let applied = completion.apply(beginning);
                    let parsed = language.parse_as_of(&applied, today);
                    let found = parsed
                        .phrases()
                        .iter()
                        .any(|p| p.clause() == completion.clause());
                    assert!(
                        found,
                        "{locale}: {beginning:?} + {:?} → {applied:?}",
                        completion.text()
                    );
                    checked += 1;
                }
            }
        }
    }
    assert!(checked > 1000, "only {checked} suggestions checked");
}
