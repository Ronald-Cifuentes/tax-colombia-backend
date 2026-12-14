use std::fmt::Write as _;
use std::io::{Cursor, Write};

use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use super::{column, embedded_invoice, purchase, report_codes};

pub const INVOICE: &str = r#"<Invoice xmlns="urn:oasis:names:specification:ubl:schema:xsd:Invoice-2" xmlns:cbc="urn:oasis:names:specification:ubl:schema:xsd:CommonBasicComponents-2" xmlns:cac="urn:oasis:names:specification:ubl:schema:xsd:CommonAggregateComponents-2" xmlns:sts="urn:dian:gov:co:facturaelectronica:Structures-2-1"><sts:Prefix>SETP</sts:Prefix><cbc:ProfileExecutionID>2</cbc:ProfileExecutionID><cbc:ID>SETP990000001</cbc:ID><cbc:UUID>abc123</cbc:UUID><cbc:IssueDate>2026-12-11</cbc:IssueDate><cbc:IssueTime>10:15:30-05:00</cbc:IssueTime><cbc:InvoiceTypeCode>01</cbc:InvoiceTypeCode><cac:AccountingSupplierParty><cac:Party><cac:PartyTaxScheme><cbc:RegistrationName>PROVEEDOR SAS</cbc:RegistrationName><cbc:CompanyID>900765432</cbc:CompanyID></cac:PartyTaxScheme></cac:Party></cac:AccountingSupplierParty><cac:AccountingCustomerParty><cac:Party><cac:PartyName><cbc:Name>COMPRADOR</cbc:Name></cac:PartyName><cac:PartyTaxScheme><cbc:CompanyID>900123456</cbc:CompanyID></cac:PartyTaxScheme></cac:Party></cac:AccountingCustomerParty><cac:LegalMonetaryTotal><cbc:LineExtensionAmount>100000.00</cbc:LineExtensionAmount><cbc:TaxInclusiveAmount>119000.00</cbc:TaxInclusiveAmount><cbc:PayableAmount>119000.00</cbc:PayableAmount></cac:LegalMonetaryTotal></Invoice>"#;

#[test]
fn purchases_are_read_from_invoices() {
    let parsed = purchase(INVOICE).expect("invoice");
    assert_eq!(parsed.identification_number, "900765432");
    assert_eq!(parsed.dv, "6");
    assert_eq!(parsed.name_seller, "PROVEEDOR SAS");
    assert_eq!(parsed.customer, "900123456");
    assert_eq!(parsed.customer_name, "COMPRADOR");
    assert_eq!(parsed.prefix, "SETP");
    assert_eq!(parsed.number, "SETP990000001");
    assert_eq!(parsed.date_issue, "2026-12-11 10:15:30");
    assert!((parsed.total_tax - 19000.0).abs() < f64::EPSILON);
    assert_eq!(parsed.type_document_id, 1);
    assert_eq!(parsed.json()["acu_recibo"], 0);
    assert!(purchase("not xml").is_none());
}

#[test]
fn invoices_are_found_inside_attached_documents() {
    let attached = format!(
        "<AttachedDocument><Description><![CDATA[<ApplicationResponse/>]]></Description><Description><![CDATA[{INVOICE}]]></Description></AttachedDocument>"
    );
    assert_eq!(embedded_invoice(&attached).as_deref(), Some(INVOICE));
    assert_eq!(embedded_invoice(INVOICE).as_deref(), Some(INVOICE));
    assert!(embedded_invoice("<CreditNote/>").is_none());
    assert!(embedded_invoice("<").is_none());
}

fn workbook(rows: &[(&str, &str, &str)]) -> Vec<u8> {
    let mut archive = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default();
    archive
        .start_file("xl/sharedStrings.xml", options)
        .expect("shared");
    archive.write_all(b"<sst><si><t>CUFE/CUDE</t></si><si><t>NIT Receptor</t></si><si><r><t>Grup</t></r><r><t>o</t></r></si></sst>").expect("shared strings");
    archive
        .start_file("xl/worksheets/sheet1.xml", options)
        .expect("sheet");
    let mut sheet = String::from(
        "<worksheet><sheetData><row r=\"1\"><c r=\"A1\" t=\"s\"><v>0</v></c><c r=\"B1\" t=\"s\"><v>1</v></c><c r=\"C1\" t=\"s\"><v>2</v></c></row>",
    );
    for (index, (code, receiver, group)) in rows.iter().enumerate() {
        let line = index + 2;
        write!(
            sheet,
            "<row r=\"{line}\"><c r=\"A{line}\" t=\"inlineStr\"><is><t>{code}</t></is></c><c r=\"B{line}\"><v>{receiver}</v></c><c r=\"C{line}\" t=\"inlineStr\"><is><t>{group}</t></is></c></row>"
        )
        .expect("row");
    }
    sheet.push_str("</sheetData></worksheet>");
    archive.write_all(sheet.as_bytes()).expect("sheet rows");
    archive.finish().expect("workbook").into_inner()
}

#[test]
fn dian_reports_list_the_codes_received_by_the_company() {
    let report = workbook(&[
        ("cufe-1", "900123456", "Recibido"),
        ("cufe-2", "800197268", "Emitido"),
        (" ", "900123456", "Recibido"),
    ]);
    assert_eq!(
        report_codes(report, "900123456"),
        Some(vec!["cufe-1".to_owned()])
    );
    assert_eq!(report_codes(b"not a zip".to_vec(), "900123456"), None);
    let mut archive = ZipWriter::new(Cursor::new(Vec::new()));
    archive
        .start_file("xl/worksheets/sheet1.xml", SimpleFileOptions::default())
        .expect("sheet");
    archive.write_all(b"<worksheet><sheetData><row r=\"1\"><c r=\"A1\" t=\"inlineStr\"><is><t>Otro</t></is></c></row></sheetData></worksheet>").expect("rows");
    assert_eq!(
        report_codes(archive.finish().expect("zip").into_inner(), "900123456"),
        None
    );
}

#[test]
fn spreadsheet_columns_are_zero_based() {
    assert_eq!(column("A1"), 0);
    assert_eq!(column("C7"), 2);
    assert_eq!(column("AA10"), 26);
}
