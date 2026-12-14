use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::State;
use axum::http::{StatusCode, Uri};
use axum::routing::{get, post};

pub const FAULT: &str = "<s:Envelope xmlns:s=\"http://www.w3.org/2003/05/soap-envelope\" xmlns:a=\"http://www.w3.org/2005/08/addressing\"><s:Header><a:Action s:mustUnderstand=\"1\">http://www.w3.org/2005/08/addressing/soap/fault</a:Action></s:Header><s:Body><s:Fault><s:Code><s:Value>s:Client</s:Value></s:Code><s:Reason><s:Text xml:lang=\"en-US\">The creator of this fault did not specify a Reason.</s:Text></s:Reason></s:Fault></s:Body></s:Envelope>";

#[derive(Clone, Default)]
pub struct Dian {
    answers: Arc<Mutex<HashMap<String, (u16, String)>>>,
    pages: Arc<Mutex<HashMap<String, String>>>,
    requests: Arc<Mutex<Vec<String>>>,
}

impl Dian {
    pub fn page(&self, path_and_query: &str, body: impl Into<String>) {
        self.pages
            .lock()
            .expect("pages lock")
            .insert(path_and_query.to_owned(), body.into());
    }

    pub fn answer(&self, operation: &str, status: u16, body: impl Into<String>) {
        self.answers
            .lock()
            .expect("answers lock")
            .insert(operation.to_owned(), (status, body.into()));
    }

    pub fn requests(&self) -> Vec<String> {
        self.requests.lock().expect("requests lock").clone()
    }
}

fn operation(envelope: &str) -> String {
    envelope
        .split("<soap:Body>")
        .nth(1)
        .and_then(|body| body.strip_prefix("<wcf:"))
        .and_then(|rest| rest.split(['>', ' ']).next())
        .unwrap_or_default()
        .to_owned()
}

async fn respond(State(dian): State<Dian>, envelope: String) -> (StatusCode, String) {
    let name = operation(&envelope);
    dian.requests.lock().expect("requests lock").push(envelope);
    let answer = dian
        .answers
        .lock()
        .expect("answers lock")
        .get(&name)
        .cloned();
    match answer {
        Some((status, body)) => (StatusCode::from_u16(status).expect("status"), body),
        None => (StatusCode::INTERNAL_SERVER_ERROR, FAULT.to_owned()),
    }
}

async fn page(State(dian): State<Dian>, uri: Uri) -> (StatusCode, String) {
    let key = uri
        .path_and_query()
        .map(ToString::to_string)
        .unwrap_or_default();
    dian.requests
        .lock()
        .expect("requests lock")
        .push(format!("GET {key}"));
    match dian.pages.lock().expect("pages lock").get(&key).cloned() {
        Some(body) => (StatusCode::OK, body),
        None => (StatusCode::NOT_FOUND, String::new()),
    }
}

pub async fn start() -> (String, Dian) {
    let dian = Dian::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("dian listener");
    let url = format!(
        "http://{}/WcfDianCustomerServices.svc",
        listener.local_addr().expect("dian address")
    );
    let app = Router::new()
        .route("/WcfDianCustomerServices.svc", post(respond))
        .fallback(get(page))
        .with_state(dian.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.expect("fake dian serves") });
    (url, dian)
}
