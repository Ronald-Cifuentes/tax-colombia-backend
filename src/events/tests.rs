use serde_json::json;

use super::{catalog_events, event_outcome, synthetic_attachment};

#[test]
fn invoices_are_wrapped_like_attached_documents() {
    let wrapped = synthetic_attachment("<Invoice><cbc:Note>]]></cbc:Note></Invoice>");
    let document = roxmltree::Document::parse(&wrapped).expect("well formed");
    let texts: Vec<&str> = document
        .descendants()
        .filter_map(|node| node.text())
        .collect();
    assert!(texts.contains(&"<ApplicationResponse></ApplicationResponse>"));
    assert!(
        texts
            .iter()
            .any(|text| text.contains("<Invoice>") && text.contains("]]>"))
    );
}

#[test]
fn public_catalog_tables_become_event_lists() {
    let html = "<table><tr><td>030</td><td>Acuse de recibo</td><td>2026-12-11</td><td>900765432</td><td><b>CLIENTE</b></td><td>900123456</td><td>EMPRESA</td></tr></table>";
    let events = catalog_events(html);
    assert_eq!(events["Evento_030"][0]["Descripción"], "Acuse de recibo");
    assert_eq!(events["Evento_030"][0]["Emisor"], "CLIENTE");
    assert_eq!(events["Evento_031"], json!([]));
    assert_eq!(
        catalog_events("<html></html>"),
        json!({"success": "false", "message": "Sin eventos!"})
    );
    let truncated = catalog_events("<td>034</td>");
    assert_eq!(truncated["Evento_034"][0]["Receptor"], "");
}

#[test]
fn event_outcomes_collect_every_dian_error() {
    let result = |errors: serde_json::Value| json!({"success": true, "message": "m", "ResponseDian": {"Envelope": {"Body": {"SendEventUpdateStatusResponse": {"SendEventUpdateStatusResult": {"IsValid": "false", "StatusMessage": "Rechazado", "ErrorMessage": errors}}}}}});
    assert_eq!(
        event_outcome(&result(json!({"string": ["a", "b"]})))["detail"],
        "Rechazado | a | b"
    );
    assert_eq!(event_outcome(&result(json!([])))["detail"], "Rechazado");
    assert_eq!(
        event_outcome(&result(json!({"string": "c"})))["detail"],
        "Rechazado | c"
    );
    let accepted = json!({"success": true, "ResponseDian": {"Envelope": {"Body": {"SendEventUpdateStatusResponse": {"SendEventUpdateStatusResult": {"IsValid": "true", "StatusMessage": "Procesado"}}}}}});
    assert_eq!(
        event_outcome(&accepted),
        json!({"success": true, "message": "Procesado"})
    );
    assert_eq!(
        event_outcome(&json!({"success": false, "message": "caido"})),
        json!({"success": false, "message": "caido"})
    );
}
