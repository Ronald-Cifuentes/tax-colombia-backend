use serde_json::json;

use super::{fields, slice};

#[test]
fn legal_entities_are_read_from_the_numbered_boxes() {
    let read = fields(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/rut/juridica.txt"
    )));
    assert_eq!(
        read,
        json!({
            "nit": "900123456", "dv": "8", "organization_text": "Persona jurídica", "organization_code": 1, "type_organization_id": 1,
            "type_document_identification_id": 6, "business_name": "ORACLE TEST SAS", "department_code": "76", "department_text": "Valle del Cauca",
            "municipality_code": "76001", "municipality_text": "Cali", "department_id": 31, "municipality_id": 1006, "address": "CALLE 1 # 2-3 OFICINA 4",
            "email": "facturacion@oracle.test", "phone": "3001234567", "type_regime_id": 1, "type_liability_id": 117, "merchant_registration": "1234567"
        })
    );
}

#[test]
fn natural_people_are_named_from_their_surnames_and_names() {
    let read = fields(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/rut/natural.txt"
    )));
    assert_eq!(
        read,
        json!({
            "nit": "1020304050", "dv": "8", "organization_text": "Persona natural o sucesión ilíquida", "organization_code": 2, "type_organization_id": 2,
            "type_document_identification_id": 3, "business_name": "ANA MARIA PEREZ GOMEZ", "department_code": "00", "department_text": "Bogota",
            "municipality_code": "00999", "municipality_text": "Bogotá, D.C.", "department_id": 5, "municipality_id": 149, "email": "persona@correo.test",
            "phone": "6015551234", "type_regime_id": 2, "type_liability_id": 7, "merchant_registration": "12345678"
        })
    );
}

#[test]
fn missing_or_unreadable_boxes_are_left_out() {
    assert_eq!(fields(""), json!({}));
    assert_eq!(
        fields("5. Número de Identificación Tributaria\nIDENTIFICACIÓN\n9 9"),
        json!({})
    );
    assert_eq!(
        fields("5. Número de Identificación Tributaria\n1 2 3 4 5 6 7 8 9"),
        json!({})
    );
    assert_eq!(
        fields("24. Tipo de contribuyente\nPersona natural  2"),
        json!({"organization_text": "Persona natural", "organization_code": 2, "type_organization_id": 2, "type_document_identification_id": 3})
    );
    assert_eq!(
        fields("24. Tipo de contribuyente\nOtra  9"),
        json!({"organization_text": "Otra", "organization_code": 9})
    );
    assert_eq!(
        fields("24. Tipo de contribuyente\nLugar de expedición"),
        json!({})
    );
    assert_eq!(fields("31. Primer apellido\n35. Razón social"), json!({}));
    assert_eq!(fields("24. Tipo de contribuyente\nsin datos"), json!({}));
    assert_eq!(fields("39. Departamento 40. Ciudad\nsin datos"), json!({}));
    let unknown =
        fields("39. Departamento 40. Ciudad\nCOLOMBIA  1 6 9 Atlantida   0 0 Nada   9 9 9");
    assert_eq!(unknown["department_code"], "00");
    assert!(unknown.get("department_id").is_none());
    let town = fields(
        "39. Departamento 40. Ciudad\nCOLOMBIA  1 6 9 Valle del Cauca   7 6 Ninguno   9 9 9",
    );
    assert_eq!(
        (town["department_id"].clone(), town.get("municipality_id")),
        (json!(31), None)
    );
    assert_eq!(fields("44. Teléfono 1   1 2"), json!({}));
    assert_eq!(
        fields("Responsabilidades, Calidades y Atributos\n47 - Simple\nIMPORTANTE:"),
        json!({"type_regime_id": 2, "type_liability_id": 112})
    );
}

#[test]
fn columns_are_cut_by_characters() {
    assert_eq!(slice("ñandú", -2, Some(2)), "ña");
    assert_eq!(slice("ñandú", 3, Some(3)), "");
    assert_eq!(slice("ñandú", 3, None), "dú");
}
