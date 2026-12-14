use super::media_type;

#[test]
fn media_types_follow_the_extension() {
    assert_eq!(media_type("FES-1.PDF"), "application/pdf");
    assert_eq!(media_type("ad.xml"), "application/xml");
    assert_eq!(media_type("ad.zip"), "application/zip");
    assert_eq!(media_type("logo.jpg"), "image/jpeg");
    assert_eq!(media_type("logo.jpeg"), "image/jpeg");
    assert_eq!(media_type("logo.png"), "image/png");
    assert_eq!(media_type("data.json"), "application/json");
    assert_eq!(media_type("noextension"), "application/octet-stream");
}

#[test]
fn file_names_that_cannot_be_headers_are_served_without_a_disposition() {
    let named = super::file_response(b"%PDF".to_vec(), "factura.pdf", "attachment");
    assert_eq!(
        named.headers()["content-disposition"],
        "attachment; filename=\"factura.pdf\""
    );
    let unnamed = super::file_response(b"%PDF".to_vec(), "factura\u{1}.pdf", "attachment");
    assert_eq!(unnamed.headers()["content-type"], "application/pdf");
    assert!(!unnamed.headers().contains_key("content-disposition"));
}
