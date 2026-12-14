use serde_json::json;

#[test]
fn json_fields_and_dates_are_decoded_and_anything_else_is_kept() {
    let row =
        json!({"client": "{\"name\": \"ACME\"}", "taxes": "no es json", "date_issue": "ayer"});
    assert_eq!(
        super::document(row),
        json!({"client": {"name": "ACME"}, "taxes": "no es json", "date_issue": "ayer"})
    );
    assert_eq!(
        super::document(json!({"date_issue": "2026-12-11 10:30:00"})),
        json!({"date_issue": "2026-12-11T15:30:00.000000Z"})
    );
}
