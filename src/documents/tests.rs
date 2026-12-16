use serde_json::json;

use super::files::{attached_name, document_files};
use super::letters::thousands;
use super::{CONTINGENCY, KINDS, flag};

#[test]
fn file_names_follow_apidian() {
    let names = document_files("NC", "NC77");
    assert_eq!(names.unsigned, "NC-NC77.xml");
    assert_eq!(names.signed, "NCS-NC77.xml");
    assert_eq!(names.package, "NCS-NC77.zip");
    assert_eq!(names.request, "ReqNC-NC77.xml");
    assert_eq!(names.response, "RptaNC-NC77.xml");
    assert_eq!(names.pdf, "NCS-NC77.pdf");
    assert_eq!(
        attached_name("fv09018462800002500000166"),
        "ad09018462800002500000166"
    );
    assert_eq!(
        attached_name("nc09018462800002500000002"),
        "ad09018462800002500000002"
    );
    assert_eq!(
        attached_name("dse09018462800002500000001"),
        "ad09018462800002500000001"
    );
    assert_eq!(
        attached_name("ar03009018462800002500000001"),
        "ad03009018462800002500000001"
    );
}

#[test]
fn flags_follow_php_truthiness() {
    let data = json!({"yes": true, "no": false, "one": 1, "zero": 0.0, "text": "si", "empty": "", "nought": "0", "list": [0], "none": [], "map": {"a": 0}, "blank": {}, "null": null});
    let truthy = ["yes", "one", "text", "list", "map"];
    for field in [
        "yes", "no", "one", "zero", "text", "empty", "nought", "list", "none", "map", "blank",
        "null", "absent",
    ] {
        assert_eq!(flag(&data, field), truthy.contains(&field), "{field}");
    }
}

#[test]
fn every_kind_has_rules_with_resolution_placeholders() {
    for kind in &KINDS {
        assert!(
            kind.rules.contains("resolution_setting:{configured}"),
            "{}",
            kind.path
        );
        assert!(kind.rules.contains("between:{from},{to}"), "{}", kind.path);
    }
    let duplicate_keys: Vec<&str> = KINDS.iter().map(super::Kind::duplicate_key).collect();
    assert_eq!(
        duplicate_keys,
        [
            "cufe", "cufe", "cufe", "cufe", "cufe", "cufe", "cude", "cude", "cufe", "cufe", "cufe"
        ]
    );
    assert_eq!(CONTINGENCY.code_key, "cude");
}

#[test]
fn amounts_render_like_php_number_format() {
    assert_eq!(thousands(119_950.0), "119,950.00");
    assert_eq!(thousands(1_234_567.891), "1,234,567.89");
    assert_eq!(thousands(-5.5), "-5.50");
    assert_eq!(thousands(0.0), "0.00");
}

#[test]
fn signatures_go_in_the_first_empty_extension() {
    let xml = |contents: &str| {
        format!(
            "<Invoice xmlns:ext=\"urn:ext\"><ext:UBLExtensions>{contents}</ext:UBLExtensions></Invoice>"
        )
    };
    let filled =
        "<ext:UBLExtension><ext:ExtensionContent><Data/></ext:ExtensionContent></ext:UBLExtension>";
    let empty = "<ext:UBLExtension><ext:ExtensionContent/></ext:UBLExtension>";
    assert_eq!(
        super::pipeline::signature_slot(&xml(&format!("{filled}{empty}"))),
        1
    );
    assert_eq!(
        super::pipeline::signature_slot(&xml(&format!("{filled}{filled}{empty}"))),
        2
    );
    assert_eq!(super::pipeline::signature_slot(&xml(filled)), 1);
    assert_eq!(super::pipeline::signature_slot("<"), 1);
}

#[test]
fn text_reads_strings_and_numbers_only() {
    assert_eq!(super::text(&json!("x")), Some("x".to_owned()));
    assert_eq!(super::text(&json!(7)), Some("7".to_owned()));
    assert_eq!(super::text(&json!(true)), None);
}

#[test]
fn batches_hold_a_bounded_number_of_documents() {
    let mut archive = super::batch::append(None, "fv1.xml", "<Invoice/>").expect("first document");
    for index in 2..=super::batch::LIMIT {
        archive = super::batch::append(Some(archive), &format!("fv{index}.xml"), "<Invoice/>")
            .expect("document within the limit");
    }
    assert!(super::batch::append(Some(archive), "fv-extra.xml", "<Invoice/>").is_err());
    assert!(super::batch::append(Some(b"not a zip".to_vec()), "fv.xml", "<Invoice/>").is_err());
    assert!(super::batch::location(1, "../escape").is_err());
}

#[test]
fn authorized_numbers_are_read_from_dian_status_messages() {
    assert_eq!(
        super::printing::authorized_number(
            "La Factura electrónica SETP-990000001, ha sido autorizada."
        ),
        "SETP990000001"
    );
    assert_eq!(
        super::printing::authorized_number(
            "La Nota de crédito electrónica NC-7, ha sido autorizada."
        ),
        "NC7"
    );
    assert_eq!(super::printing::family_of(26), super::Family::CreditNote);
    assert_eq!(super::printing::family_of(25), super::Family::DebitNote);
    assert_eq!(
        super::printing::family_of(1),
        super::Family::Invoice(dian::invoice::InvoiceOperation::Standard)
    );
    let (qr, moment) = super::printing::signed_details(
        "<Invoice><cbc:IssueDate xmlns:cbc=\"c\">2026-12-11</cbc:IssueDate><cbc:IssueTime xmlns:cbc=\"c\">10:15:30-05:00</cbc:IssueTime><sts:QRCode xmlns:sts=\"s\">QR</sts:QRCode></Invoice>",
    );
    assert_eq!(
        (qr.as_str(), moment),
        ("QR", Some(("2026-12-11".to_owned(), "10:15:30".to_owned())))
    );
    assert_eq!(super::printing::signed_details("<"), (String::new(), None));
}

fn single_page_pdf(inherited_box: bool) -> Vec<u8> {
    let media_box = lopdf::Object::Array(
        [0, 0, 595, 842]
            .into_iter()
            .map(lopdf::Object::Integer)
            .collect(),
    );
    let mut document = lopdf::Document::with_version("1.5");
    let tree_id = document.new_object_id();
    let mut page = lopdf::Dictionary::new();
    page.set("Type", lopdf::Object::Name(b"Page".to_vec()));
    page.set("Parent", tree_id);
    if !inherited_box {
        page.set("MediaBox", media_box.clone());
    }
    let page_id = document.add_object(page);
    let mut tree = lopdf::Dictionary::new();
    tree.set("Type", lopdf::Object::Name(b"Pages".to_vec()));
    tree.set(
        "Kids",
        lopdf::Object::Array(vec![lopdf::Object::Reference(page_id)]),
    );
    tree.set("Count", 1);
    if inherited_box {
        tree.set("MediaBox", media_box);
    }
    document
        .objects
        .insert(tree_id, lopdf::Object::Dictionary(tree));
    let mut catalog = lopdf::Dictionary::new();
    catalog.set("Type", lopdf::Object::Name(b"Catalog".to_vec()));
    catalog.set("Pages", tree_id);
    let catalog_id = document.add_object(catalog);
    document.trailer.set("Root", catalog_id);
    let mut bytes = Vec::new();
    document.save_to(&mut bytes).expect("pdf written");
    bytes
}

#[test]
fn pdfs_are_merged_keeping_inherited_page_attributes() {
    let merged =
        super::printing::merge(&[single_page_pdf(false), single_page_pdf(true)]).expect("merged");
    let document = lopdf::Document::load_mem(&merged).expect("valid PDF");
    let pages = document.get_pages();
    assert_eq!(pages.len(), 2);
    for page in pages.values() {
        assert!(
            document
                .get_dictionary(*page)
                .expect("page")
                .get(b"MediaBox")
                .is_ok()
        );
    }
    assert!(super::printing::merge(&[b"not a pdf".to_vec()]).is_err());
    let prefixes: Vec<&str> = [1, 4, 5, 9, 10, 11]
        .into_iter()
        .map(super::printing::signed_prefix)
        .collect();
    assert_eq!(prefixes, ["FES-", "NCS-", "NDS-", "NIS-", "NAS-", "DSS-"]);
}

fn range(
    type_document_id: u64,
    resolution: &str,
    prefix: &str,
) -> crate::companies::NumberingRange {
    crate::companies::NumberingRange {
        id: 1,
        type_document_id,
        type_environment_id: Some(2),
        prefix: Some(prefix.to_owned()),
        resolution: Some(resolution.to_owned()),
        resolution_date: None,
        technical_key: None,
        from: 1,
        to: 10,
        date_from: None,
        date_to: None,
        created_at: None,
        updated_at: None,
    }
}

#[test]
fn resolutions_are_chosen_by_type_number_and_prefix() {
    let ranges = [
        range(1, "A", "SETP"),
        range(1, "B", "SETQ"),
        range(1, "B", "SETR"),
        range(4, "C", "NC"),
    ];
    let chosen = |type_document_id: u64, data: serde_json::Value| {
        super::select_resolution(&ranges, type_document_id, &data)
            .and_then(|range| range.prefix.clone())
    };
    assert_eq!(chosen(4, json!({})).as_deref(), Some("NC"));
    assert_eq!(
        chosen(1, json!({"resolution_number": "A"})).as_deref(),
        Some("SETP")
    );
    assert_eq!(
        chosen(1, json!({"resolution_number": "B", "prefix": "SETR"})).as_deref(),
        Some("SETR")
    );
    assert_eq!(chosen(1, json!({"resolution_number": "Z"})), None);
}

#[test]
fn issuer_codes_and_catalog_urls_follow_the_environment() {
    assert!(super::issuer_codes(2, 35).is_ok());
    assert!(super::issuer_codes(99, 35).is_err());
    assert!(super::issuer_codes(2, 9999).is_err());
    assert_eq!(super::catalog_url(1), "https://catalogo-vpfe.dian.gov.co");
    assert_eq!(
        super::catalog_url(2),
        "https://catalogo-vpfe-hab.dian.gov.co"
    );
}

#[test]
fn kinds_are_built_from_their_codes() {
    let built = super::kind(
        "demo",
        "",
        super::Family::CreditNote,
        ("NC", "cude"),
        super::Line::Invoices,
    );
    assert_eq!(
        (built.path, built.unsigned, built.code_key),
        ("demo", "NC", "cude")
    );
}
