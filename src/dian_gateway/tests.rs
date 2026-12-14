use serde_json::json;

use super::envelope_json;

#[test]
fn answers_that_are_not_xml_are_kept_as_text() {
    assert_eq!(
        envelope_json("Servicio en mantenimiento"),
        json!("Servicio en mantenimiento")
    );
}
