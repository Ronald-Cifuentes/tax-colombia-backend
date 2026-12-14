use super::{cells, identified};

#[test]
fn table_cells_keep_only_visible_text() {
    assert_eq!(
        cells("<table><tr><td class=\"x\"> A <b>bold</b>\n text </td><td></td></tr></table>"),
        ["A bold text", ""]
    );
    assert_eq!(cells("<p>no table</p>"), Vec::<String>::new());
}

#[test]
fn identified_elements_expose_their_first_and_full_text() {
    let html =
        "<div><h1 id=\"titEtiqueta\" class=\"t\">  EMPRESA SAS <span>(activa)</span></h1></div>";
    assert_eq!(
        identified(html, "titEtiqueta"),
        Some(("EMPRESA SAS".to_owned(), "EMPRESA SAS (activa)".to_owned()))
    );
    assert_eq!(identified(html, "missing"), None);
    assert_eq!(identified("id=\"x\"", "x"), None);
}
