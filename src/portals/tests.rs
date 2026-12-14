use std::collections::HashMap;

use super::listings::{DOCUMENT_TYPES, Search};
use super::notice;

fn query(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect()
}

#[test]
fn search_codes_follow_the_original_selects() {
    let fields = [("6", "date"), ("9", "prefix")];
    let typed = Search::of(
        &query(&[
            ("search_field", "11"),
            ("search_value", "99"),
            ("page", "3"),
        ]),
        &DOCUMENT_TYPES,
        &fields,
    );
    assert_eq!(
        typed,
        Search {
            field: "type",
            kind: 11,
            like: "%99%".to_owned(),
            page: 3
        }
    );
    let dated = Search::of(
        &query(&[("search_field", "6"), ("search_value", "2026")]),
        &DOCUMENT_TYPES,
        &fields,
    );
    assert_eq!(
        dated,
        Search {
            field: "date",
            kind: 6,
            like: "%2026%".to_owned(),
            page: 1
        }
    );
    let unknown = Search::of(
        &query(&[("search_field", "Seleccione campo para filtrar.")]),
        &DOCUMENT_TYPES,
        &fields,
    );
    assert_eq!(
        unknown,
        Search {
            field: "",
            kind: 0,
            like: "%%".to_owned(),
            page: 1
        }
    );
    assert_eq!(
        notice("t", "m"),
        serde_json::json!({"title": "t", "message": "m"})
    );
}
