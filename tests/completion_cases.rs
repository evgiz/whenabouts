//! Runs the cases in `tests/completion_cases/<locale>.toml`.
//!
//! Each case is a query and what a user would expect to be suggested for it,
//! as the text that replaces what was typed ("in summer" for "in sum"),
//! grouped in sections. There are three ways to say it:
//!
//! - `"query" = ["a", "b"]`: the best suggestions, in order. More may follow.
//!   An empty list means there must be none.
//! - `"query" = { includes = ["a", "b"] }`: each is among the first 20, in any order.
//! - `"query" = { exact = ["a", "b"] }`: these and no others, in order.
//!
//! Cases in a section called `todo` are what should work but doesn't yet.
//! They are not run.

use std::collections::BTreeMap;
use std::fs;

use whenabouts::{Language, date};

/// How many suggestions `includes` looks through.
const INCLUDES_WITHIN: usize = 20;

#[test]
fn norwegian() {
    run_cases("nb");
}

#[test]
fn english() {
    run_cases("en");
}

fn run_cases(locale: &str) {
    let path = format!(
        "{}/tests/completion_cases/{locale}.toml",
        env!("CARGO_MANIFEST_DIR")
    );
    let sections: BTreeMap<String, BTreeMap<String, toml::Value>> =
        toml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    let language = Language::for_locale(locale).unwrap();

    let mut failures = Vec::new();
    let mut total = 0;
    for (section, cases) in &sections {
        if section == "todo" {
            continue;
        }
        for (query, value) in cases {
            total += 1;
            let expectation = Expectation::read(query, value);
            let suggestions = |count: usize| -> Vec<String> {
                language
                    .complete_as_of(query, date(2026, 10, 15))
                    .take(count)
                    .map(|completion| completion.text().to_string())
                    .collect()
            };
            let (ok, actual) = match &expectation {
                Expectation::Top(expected) => {
                    let actual = suggestions(expected.len().max(5));
                    let ok = if expected.is_empty() {
                        actual.is_empty()
                    } else {
                        actual.len() >= expected.len() && actual[..expected.len()] == expected[..]
                    };
                    (ok, actual)
                }
                Expectation::Includes(expected) => {
                    let actual = suggestions(INCLUDES_WITHIN);
                    (expected.iter().all(|text| actual.contains(text)), actual)
                }
                Expectation::Exact(expected) => {
                    let actual = suggestions(usize::MAX);
                    (actual == *expected, actual)
                }
            };
            if !ok {
                failures.push(format!(
                    "[{section}] {query:?}\n  expected: {expectation}\n  actual:   {actual:?}"
                ));
            }
        }
    }

    assert!(
        failures.is_empty(),
        "{} of {total} cases failed:\n\n{}\n",
        failures.len(),
        failures.join("\n\n")
    );
}

enum Expectation {
    Top(Vec<String>),
    Includes(Vec<String>),
    Exact(Vec<String>),
}

impl Expectation {
    fn read(query: &str, value: &toml::Value) -> Expectation {
        let strings = |value: &toml::Value| -> Vec<String> {
            value
                .as_array()
                .unwrap_or_else(|| panic!("{query:?}: expected a list"))
                .iter()
                .map(|item| item.as_str().expect("a list of strings").to_string())
                .collect()
        };
        match value.as_table() {
            None => Expectation::Top(strings(value)),
            Some(table) => match (table.get("includes"), table.get("exact")) {
                (Some(list), None) => Expectation::Includes(strings(list)),
                (None, Some(list)) => Expectation::Exact(strings(list)),
                _ => panic!("{query:?}: expected `includes` or `exact`"),
            },
        }
    }
}

impl std::fmt::Display for Expectation {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Expectation::Top(list) => write!(f, "{list:?}"),
            Expectation::Includes(list) => write!(f, "includes {list:?}"),
            Expectation::Exact(list) => write!(f, "exactly {list:?}"),
        }
    }
}
