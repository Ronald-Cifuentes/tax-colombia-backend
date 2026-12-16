use dian::events::{EventRequest, ReceivedInvoice};
use dian::header::Moment;
use dian::unique_code::Stamped;
use dian_pdf::printable_document::Resolution;
use dian_pdf::requests::{Context, RepresentationRequest, event};
use dian_pdf::templates::Template;
use dian_transmission::DianResponse;
use roxmltree::Document;
use serde_json::{Value, json};

use super::Emission;
use crate::api::Failure;
use crate::documents::{self, Attachment, escape};
use crate::mail::{Letter, Smtp};
use crate::xml::text_at;

const RULE_WIDTH: usize = 123;
const SUPPLIER_EMAIL: [&str; 4] = [
    "AccountingSupplierParty",
    "Party",
    "Contact",
    "ElectronicMail",
];

pub(super) struct Sent<'a> {
    pub(super) data: &'a Value,
    pub(super) tacit: bool,
    pub(super) received: &'a str,
    pub(super) signed: &'a str,
    pub(super) code: &'a str,
    pub(super) answer: &'a DianResponse,
    pub(super) name: &'a str,
    pub(super) pdf: &'a str,
}

impl Emission<'_> {
    pub(super) async fn print(
        &self,
        request: &EventRequest,
        invoice: &ReceivedInvoice,
        stamped: &Stamped,
        today: Moment<'_>,
    ) -> Result<Vec<u8>, Failure> {
        let document = event(
            request,
            invoice,
            &Context {
                company: &documents::engine_company(self.tenant),
                resolution: &Resolution::default(),
                stamped,
                today,
                template: Template::select(
                    u8::try_from(self.tenant.company.graphic_representation_template).ok(),
                    None,
                    false,
                ),
                representation: &RepresentationRequest::default(),
            },
        );
        tokio::task::spawn_blocking(move || dian_pdf::render(&document))
            .await
            .map_err(Failure::internal)?
            .map_err(Failure::internal)
    }

    pub(super) async fn mail(&self, sent: Sent<'_>) -> Result<(), Failure> {
        let [
            receiver_id,
            receiver_name,
            sender_id,
            sender,
            number,
            referenced,
            code,
            issued,
        ] = {
            let parsed = Document::parse(sent.signed).map_err(Failure::internal)?;
            let field = |steps: &[&str]| text_at(parsed.root_element(), steps);
            [
                field(&["ReceiverParty", "PartyTaxScheme", "CompanyID"]),
                field(&["ReceiverParty", "PartyTaxScheme", "RegistrationName"]),
                field(&["SenderParty", "PartyTaxScheme", "CompanyID"]),
                field(&["SenderParty", "PartyTaxScheme", "RegistrationName"]),
                field(&["ID"]),
                field(&["DocumentResponse", "DocumentReference", "ID"]),
                field(&["DocumentResponse", "Response", "ResponseCode"]),
                format!("{} {}", field(&["IssueDate"]), field(&["IssueTime"])),
            ]
        };
        let answer = DianResponse {
            xml_file_name: Some(sent.name.to_owned()),
            ..sent.answer.clone()
        };
        let (attached, _) = documents::attachment(&Attachment {
            platform: self.platform,
            tenant: self.tenant,
            credentials: &self.inquiry.credentials,
            environment: self.environment,
            signed: sent.signed,
            answer: &answer,
            code: sent.code,
            receiver: &json!({"identification_number": receiver_id, "name": receiver_name}),
            prefix: "",
        })
        .await?;
        let archive = documents::package(
            self.platform,
            &self.tenant.company.identification_number,
            &attached,
            sent.pdf,
        )
        .await
        .map_err(Failure::internal)?;
        let subject = format!("Evento;{referenced};{sender_id};{sender};{number};{code}");
        let rule = "-".repeat(RULE_WIDTH);
        let html = format!(
            "<!doctype html><html lang=\"es\"><head><meta charset=\"UTF-8\"><meta name=\"viewport\" content=\"width=device-width, user-scalable=no, initial-scale=1.0\">\
             <title>Notificacion de Comprobante de Evento Nro {number}</title></head><body><p>Señor(a),</p><p>{receiver_name}</p><p>Numero Id. {receiver_id}</p><p></p>\
             <p>Le informamos ha recibido un documento de evento electronico de {sender}.</p><p></p><p>Número de documento: {number}</p>\
             <p>Fecha de emisión: {issued}</p><p></p><p>{rule}</p><p>Este es un sistema automático de aviso, por favor no responda este mensaje al correo.</p><p>{rule}</p></body></html>",
            number = escape(&number),
            receiver_name = escape(&receiver_name),
            receiver_id = escape(&receiver_id),
            sender = escape(&sender),
            issued = escape(&issued),
        );
        let smtp = Smtp::resolve(
            sent.data.get("smtp_parameters"),
            &self.tenant.user,
            self.platform.mail.defaults(),
        );
        let primary = if sent.tacit {
            self.tenant.user.email.clone()
        } else {
            super::embedded(sent.received, |root| text_at(root, &SUPPLIER_EMAIL))
        };
        for (to, _) in documents::recipients(sent.data, primary, &self.tenant.user.email) {
            let letter = Letter {
                to,
                subject: subject.clone(),
                html: html.clone(),
                attachments: vec![(format!("{attached}.zip"), archive.clone())],
            };
            self.platform
                .mail
                .send(&smtp, letter)
                .await
                .map_err(Failure::internal)?;
        }
        Ok(())
    }
}
