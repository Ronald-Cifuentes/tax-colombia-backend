use std::fmt::Write as _;

use serde_json::{Value, json};

use super::{company_summary, split_name};

#[test]
fn names_are_split_like_apidian() {
    assert_eq!(
        split_name("ANA")["result"],
        json!({"primer_nombre": "ANA", "otros_nombres": "", "primer_apellido": "", "segundo_apellido": ""})
    );
    assert_eq!(
        split_name("PEREZ ANA")["result"]["primer_apellido"],
        "PEREZ"
    );
    assert_eq!(
        split_name("PEREZ GOMEZ ANA")["result"]["segundo_apellido"],
        "GOMEZ"
    );
    assert_eq!(
        split_name("PEREZ GOMEZ ANA MARIA")["result"]["otros_nombres"],
        "MARIA"
    );
    assert_eq!(split_name("A B C D E"), Value::Null);
}

#[test]
fn company_pages_are_summarised_from_their_table() {
    let cells = (0..19).fold(String::new(), |mut cells, index| {
        let _ = write!(cells, "<td>cell {index}</td>");
        cells
    });
    let html = format!("<h1 id=\"titEtiqueta\">EMPRESA</h1><table><tr>{cells}</tr></table>");
    assert_eq!(
        company_summary(&html),
        json!({"success": "true", "name": "cell 6", "type": "cell 8", "direction": "cell 12", "state": "cell 10", "activity": "cell 18"})
    );
    assert_eq!(company_summary("<h1 id=\"titEtiqueta\">X</h1>")["name"], "");
    assert_eq!(
        company_summary("<html></html>"),
        json!({"success": "false", "message": "No se encontro el NIT"})
    );
}
