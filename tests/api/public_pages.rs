use std::fmt::Write as _;

use axum::http::StatusCode;
use serde_json::json;

use crate::support::{application, call, fake_dian, get, register, settings, status};

const RATES: &str = r#"<tr><td class="col-sm-6">Dólar Americano</td><td><span class="col-sm-12 dollarValue">3517,43</span></td></tr><tr><td class="col-sm-6">Euro</td><td><span class="col-sm-12 currencyValue">4100,5</span></td></tr><tr><td class="col-sm-6">Libra</td><td><span class="col-sm-12 currencyValue">5000,25</span></td></tr>"#;

#[tokio::test]
async fn exchange_rates_and_company_names_are_read_from_public_pages() {
    let (dian_url, dian) = fake_dian::start().await;
    let app = application(settings(&dian_url)).await;
    let company = register(&app).await;
    let token = Some(company.token.as_str());

    let unavailable = call(&app, "GET", "/api/ubl2.1/trm", None, None).await;
    assert_eq!(unavailable.status, StatusCode::INTERNAL_SERVER_ERROR);
    let offline = application(settings("http://127.0.0.1:9/WcfDianCustomerServices.svc")).await;
    let unreachable = get(&offline, "/api/ubl2.1/trm", None).await;
    assert!(
        unreachable["message"]
            .as_str()
            .is_some_and(|message| message.contains("unreachable")),
        "{unreachable}"
    );
    dian.page(
        "/dian/cifras/scripts/HEconomics?type=All",
        "{\"results\": []}",
    );
    assert_eq!(
        get(&app, "/api/ubl2.1/trm", None).await["message"],
        "Error al obtener los datos económicos: No se pudo obtener el ID de la DIAN"
    );
    dian.page(
        "/dian/cifras/scripts/HEconomics?type=All",
        "{\"results\": [{\"id\": 4521}]}",
    );
    assert_eq!(
        get(&app, "/api/ubl2.1/trm", None).await,
        json!({"success": true, "data": 4521})
    );
    let missing_detail = get(&app, "/api/ubl2.1/currencies", None).await;
    assert_eq!(missing_detail["currencies"], json!([]));
    dian.page(
        "/dian/cifras/Paginas/DetalleTRM.aspx?DianId=4521&IsDlg=1",
        RATES,
    );
    let currencies = get(&app, "/api/ubl2.1/currencies", None).await;
    assert_eq!(currencies["currencies"][0]["valor"], 3517.43);
    assert_eq!(currencies["currencies"][1]["moneda"], "Libra");
    dian.page("/dian/cifras/scripts/HEconomics?type=All", "no es json");
    assert_eq!(
        status(&app, "GET", "/api/ubl2.1/currencies", None, None).await,
        StatusCode::INTERNAL_SERVER_ERROR
    );

    let cells = (0..19).fold(String::new(), |mut cells, index| {
        let _ = write!(cells, "<td>celda {index}</td>");
        cells
    });
    dian.page(
        "/directory/900765432",
        format!("<h1 id=\"titEtiqueta\">PEREZ GOMEZ ANA MARIA</h1><table><tr>{cells}</tr></table>"),
    );
    let named = get(&app, "/api/ubl2.1/name-by-nit/900-765-432", token).await;
    assert_eq!(named["result"]["otros_nombres"], "MARIA");
    let searched = get(&app, "/api/ubl2.1/SearchCompany/900765432", token).await;
    assert_eq!(searched["activity"], "celda 18");
    let unknown = get(&app, "/api/ubl2.1/name-by-nit/1", token).await;
    assert_eq!(
        unknown,
        json!({"success": false, "message": "No se encontro el NIT."})
    );
    assert_eq!(
        get(&app, "/api/ubl2.1/SearchCompany/1", token).await["success"],
        "false"
    );
}
