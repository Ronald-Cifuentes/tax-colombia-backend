use serde_json::json;

use super::rates;

const PAGE: &str = r#"
<tr><td class="col-sm-6">
    Dólar Americano
</td>
<td class="col-sm-6"><span class="col-sm-12 dollarValue">
        3517,43
</span></td></tr>
<tr><td class="col-sm-6">Euro</td>
<td class="col-sm-6"><span class="col-sm-12 currencyValue">4100,5</span></td></tr>
<tr><td class="col-sm-6">
    Libra Esterlina
</td>
<td class="col-sm-6"><span class="col-sm-12 currencyValue">
    5000,25
</span></td></tr>
<tr><td class="col-sm-6"> </td>
<td class="col-sm-6"><span class="col-sm-12 currencyValue">1,5</span></td></tr>
<tr><td class="col-sm-6">Peso</td>
<td class="col-sm-6"><span class="col-sm-12 currencyValue">n/a</span></td></tr>
<tr><td class="col-sm-6">trailing</td></tr>
"#;

#[test]
fn rates_follow_apidian_scraping_rules() {
    let parsed = rates(PAGE, "2026-12-11");
    assert_eq!(
        parsed,
        [
            json!({"moneda": "Dólar Americano", "valor": 3517.43, "fecha": "2026-12-11"}),
            json!({"moneda": "Libra Esterlina", "valor": 5000.25, "fecha": "2026-12-11"}),
        ]
    );
}

#[test]
fn pages_without_rates_yield_no_currencies() {
    assert_eq!(
        rates("<html></html>", "2026-12-11"),
        Vec::<serde_json::Value>::new()
    );
}
