use super::imported;

#[test]
fn only_invoices_and_notes_are_imported() {
    assert!(imported("<Order/>").is_none());
    assert!(imported("<").is_none());
    assert!(imported("<Invoice/>").is_none());
    let note = imported("<DebitNote><cbc:ID xmlns:cbc=\"c\">ND1</cbc:ID><cac:AccountingCustomerParty xmlns:cac=\"a\"><cac:Party/></cac:AccountingCustomerParty></DebitNote>").expect("debit note");
    assert_eq!(
        (note.type_document_id, note.identifier.as_str()),
        (5, "ND1")
    );
    let credit = imported("<CreditNote><cac:AccountingCustomerParty xmlns:cac=\"a\"><cac:Party/></cac:AccountingCustomerParty></CreditNote>").expect("credit note");
    assert_eq!(credit.type_document_id, 4);
}
