use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::{Errors, Lookup, Rules, get, nit_check_digit, normalized, validate};

fn pool() -> MySqlPool {
    sqlx::mysql::MySqlPoolOptions::new()
        .acquire_timeout(std::time::Duration::from_millis(200))
        .connect_lazy("mysql://127.0.0.1:1/none")
        .expect("lazy pool")
}

async fn errors(rules: &str, data: Value) -> Value {
    let database = pool();
    match validate(
        &data,
        &Rules::parse(rules, &[]),
        &Lookup {
            database: &database,
        },
    )
    .await
    {
        Ok(()) => Value::Null,
        Err(errors) => errors.fields(),
    }
}

#[test]
fn input_is_trimmed_and_blank_strings_become_null_except_top_level_passwords() {
    let secret = dian_test_credentials::random_secret();
    let padded = format!("  {secret} ");
    let cleaned = normalized(
        json!({"name": "  ACME  ", "empty": "   ", "password": padded, "nested": {"password": padded}, "list": [" a ", ""]}),
        "",
    );
    assert_eq!(
        cleaned,
        json!({"name": "ACME", "empty": null, "password": padded, "nested": {"password": secret}, "list": ["a", null]})
    );
    assert_eq!(
        normalized(json!({"password": String::new()}), ""),
        json!({"password": null})
    );
}

#[test]
fn summaries_follow_laravel() {
    assert_eq!(Errors::single("a", "first").summary(), "first");
    let mut errors = Errors::single("a", "first");
    errors.add("a", "second".to_owned());
    assert_eq!(errors.summary(), "first (and 1 more error)");
    errors.add("b", "third".to_owned());
    assert_eq!(errors.summary(), "first (and 2 more errors)");
    assert_eq!(
        errors.fields(),
        json!({"a": ["first", "second"], "b": ["third"]})
    );
    assert_eq!(Errors::default().summary(), "");
}

#[tokio::test]
async fn required_rules_stop_validation_of_the_attribute() {
    assert_eq!(
        errors("number required|integer", json!({})).await,
        json!({"number": ["El campo number es obligatorio."]})
    );
    assert_eq!(
        errors(
            "number required|integer|between:1,5",
            json!({"number": "abcdef"})
        )
        .await,
        json!({"number": ["number debe ser un número entero.", "number tiene que estar entre 1 - 5 o no se establecio el atributo que define el minimo y maximo."]})
    );
    assert_eq!(
        errors("list required|array", json!({"list": []})).await,
        json!({"list": ["El campo list es obligatorio."]})
    );
    assert_eq!(
        errors("map required", json!({"map": {}})).await,
        json!({"map": ["El campo map es obligatorio."]})
    );
    assert_eq!(
        errors("flag required", json!({"flag": false})).await,
        Value::Null
    );
}

#[tokio::test]
async fn nullable_and_absent_attributes_skip_non_implicit_rules() {
    assert_eq!(
        errors("notes nullable|string", json!({"notes": null})).await,
        Value::Null
    );
    assert_eq!(errors("notes string", json!({})).await, Value::Null);
    assert_eq!(
        errors("notes string", json!({"notes": null})).await,
        json!({"notes": ["El campo notes debe ser una cadena de caracteres."]})
    );
    assert_eq!(
        errors("notes string", json!({"notes": " "})).await,
        Value::Null
    );
}

#[tokio::test]
async fn type_rules_follow_php_semantics() {
    let rules = "i integer\nn numeric\nb boolean\na array\ne email\nu url\nx alpha_num\nin in:1,2";
    let valid = json!({"i": "-12", "n": " 1.5e3 ", "b": "1", "a": {"k": 1}, "e": "a@b.co", "u": "https://dian.gov.co/x", "x": "Ñandú9", "in": 2});
    assert_eq!(errors(rules, valid).await, Value::Null);
    let floats = json!({"i": 5.0, "n": 3, "b": 0, "a": [], "e": "a.b@c", "u": "http://x.co", "x": 123, "in": "1"});
    assert_eq!(errors(rules, floats).await, Value::Null);
    let invalid = json!({"i": "007", "n": "12abc", "b": "yes", "a": "x", "e": "a@b@c", "u": "ftp://x", "x": "a-b", "in": 3});
    let reported = errors(rules, invalid).await;
    for field in ["i", "n", "b", "a", "e", "u", "x", "in"] {
        assert!(
            reported.get(field).is_some(),
            "{field} must fail: {reported}"
        );
    }
    assert_eq!(
        errors(
            "i integer\nn numeric\nb boolean",
            json!({"i": 1.5, "n": [1], "b": 2})
        )
        .await
        .as_object()
        .map(serde_json::Map::len),
        Some(3)
    );
    for email in [
        "@x.co", "x@", "a b@x.co", "a@.co", "a@x.co.", "a@x..co", "nobody",
    ] {
        assert!(
            errors("e email", json!({"e": email})).await.is_object(),
            "{email}"
        );
    }
    assert!(errors("i integer", json!({"i": "+5"})).await.is_null());
    assert!(errors("i integer", json!({"i": true})).await.is_object());
}

#[tokio::test]
async fn size_rules_depend_on_the_attribute_type() {
    assert_eq!(
        errors("n numeric|max:10", json!({"n": "11"})).await,
        json!({"n": ["n no debe ser mayor a 10."]})
    );
    assert_eq!(
        errors("s string|max:3", json!({"s": "ñañañ"})).await,
        json!({"s": ["s no debe ser mayor que 3 caracteres."]})
    );
    assert_eq!(
        errors("l array|min:2", json!({"l": [1]})).await,
        json!({"l": ["l debe tener al menos 2 elementos."]})
    );
    assert_eq!(
        errors("s min:2", json!({"s": "a"})).await,
        json!({"s": ["s debe contener al menos 2 caracteres."]})
    );
    assert_eq!(
        errors("n integer|min:5", json!({"n": 3})).await,
        json!({"n": ["El tamaño de n debe ser de al menos 5."]})
    );
    assert_eq!(
        errors("l array|max:1", json!({"l": {"a": 1, "b": 2}})).await,
        json!({"l": ["l no debe tener más de 1 elementos."]})
    );
    assert_eq!(
        errors("l between:1,1", json!({"l": [1, 2]})).await,
        json!({"l": ["l tiene que tener entre 1 - 1 ítems."]})
    );
    assert_eq!(
        errors("s between:1,2", json!({"s": "abc"})).await,
        json!({"s": ["s tiene que tener entre 1 - 2 caracteres."]})
    );
    assert_eq!(
        errors("n numeric|size:2", json!({"n": 3})).await,
        json!({"n": ["El tamaño de n debe ser 2."]})
    );
    assert_eq!(
        errors("s size:2", json!({"s": "abc"})).await,
        json!({"s": ["s debe contener 2 caracteres."]})
    );
    assert_eq!(
        errors("l size:2", json!({"l": [1]})).await,
        json!({"l": ["l debe contener 2 elementos."]})
    );
    assert_eq!(
        errors("n integer|between:,", json!({"n": 3})).await,
        json!({"n": ["n tiene que estar entre  -  o no se establecio el atributo que define el minimo y maximo."]})
    );
    assert_eq!(
        errors("n integer|min:1", json!({"n": "x"})).await,
        json!({"n": ["n debe ser un número entero."]})
    );
}

#[tokio::test]
async fn digits_rules_count_characters_of_numeric_text() {
    assert_eq!(errors("dv digits:1", json!({"dv": 8})).await, Value::Null);
    assert_eq!(
        errors("dv digits:1", json!({"dv": "12"})).await,
        json!({"dv": ["dv debe tener 1 dígitos."]})
    );
    assert_eq!(
        errors("phone digits_between:7,10", json!({"phone": "12"})).await,
        json!({"phone": ["teléfono debe tener entre 7 y 10 dígitos."]})
    );
    assert!(
        errors("phone digits_between:7,10", json!({"phone": "300123456x"}))
            .await
            .is_object()
    );
    assert!(
        errors("phone digits_between:7,10", json!({"phone": [1]}))
            .await
            .is_object()
    );
}

#[tokio::test]
async fn dates_and_formats() {
    let rules = "date date_format:Y-m-d|after_or_equal:2019-01-19|before_or_equal:2030-01-19\ntime date_format:H:i:s\nmoment date_format:Y-m-d H:i:s";
    assert_eq!(
        errors(
            rules,
            json!({"date": "2026-12-11", "time": "10:15:30", "moment": "2026-12-11 10:15:30"})
        )
        .await,
        Value::Null
    );
    let reported = errors(
        rules,
        json!({"date": "2031-1-5", "time": "25:00:00", "moment": "2026-12-11"}),
    )
    .await;
    assert_eq!(
        reported["date"][0],
        "fecha no corresponde al formato Y-m-d."
    );
    assert_eq!(
        reported["date"][1],
        "fecha debe ser una fecha anterior o igual a 2030-01-19."
    );
    assert_eq!(reported["time"][0], "hora no corresponde al formato H:i:s.");
    assert!(reported.get("moment").is_some());
    let fields = "date nullable\ndue after_or_equal:date\nlater after:date";
    assert_eq!(
        errors(
            fields,
            json!({"date": "2026-12-11", "due": "2026-12-10", "later": "2026-12-11"})
        )
        .await,
        json!({
            "due": ["due debe ser una fecha posterior o igual a fecha."],
            "later": ["later debe ser una fecha posterior a fecha."],
        })
    );
    assert_eq!(
        errors("due after_or_equal:date", json!({"due": "2000-01-01"})).await,
        json!({"due": ["due debe ser una fecha posterior o igual a fecha."]})
    );
    assert!(
        errors("due after_or_equal:date", json!({"due": "not a date"}))
            .await
            .is_object()
    );
    assert!(
        errors(
            "due after_or_equal:date",
            json!({"due": "2999-01-01", "date": "bad"})
        )
        .await
        .is_object()
    );
}

#[tokio::test]
async fn conditional_requirements_reference_sibling_values() {
    let rules = "kind nullable\ndue nullable|required_if:kind,=,2\nreason required_unless:kind,10,2\nmail_port required_with:mail_host,mail_username\nbackup required_without:primary";
    assert_eq!(
        errors(rules, json!({"kind": 2, "mail_host": "smtp"})).await,
        json!({
            "due": ["El campo due es obligatorio cuando kind es 2."],
            "mail_port": ["El campo mail port es obligatorio cuando mail host / mail username está presente."],
            "backup": ["El campo backup es obligatorio cuando primary no está presente."],
        })
    );
    assert_eq!(
        errors(rules, json!({"kind": "1", "primary": "x"})).await,
        json!({"reason": ["El campo reason es obligatorio a menos que kind esté en 10, 2."]})
    );
    let booleans = "flag nullable\nreference required_if:flag,true\nplain required_if:missing,null\nnumber required_if:amount,2";
    assert_eq!(
        errors(booleans, json!({"flag": true, "amount": "2.0"})).await,
        json!({
            "reference": ["El campo reference es obligatorio cuando flag es true."],
            "plain": ["El campo plain es obligatorio cuando missing es empty."],
            "number": ["El campo number es obligatorio cuando amount es 2.0."],
        })
    );
    assert_eq!(
        errors("reference required_if:flag,true", json!({"flag": false})).await,
        Value::Null
    );
    assert_eq!(
        errors("x required_if:other,a", json!({"other": ["a"]})).await,
        Value::Null
    );
}

#[tokio::test]
async fn wildcards_expand_over_lists_and_objects_with_matching_references() {
    let rules = "lines.*.amount required|numeric\nlines.*.charges.*.base required_if:lines.*.charges.*.charge,false\nmap.*.x string";
    let data = json!({
        "lines": [{"amount": "1", "charges": [{"charge": false}, {"charge": true}]}, {"charges": "none"}],
        "map": {"a": {"x": 1}, "b": 3},
    });
    assert_eq!(
        errors(rules, data).await,
        json!({
            "lines.0.charges.0.base": ["El campo lines.0.charges.0.base es obligatorio cuando lines.0.charges.0.charge es false."],
            "lines.1.amount": ["El campo lines.1.amount es obligatorio."],
            "map.a.x": ["El campo map.a.x debe ser una cadena de caracteres."],
        })
    );
    assert_eq!(
        errors("lines.*.amount required", json!({"lines": "x"})).await,
        Value::Null
    );
}

#[tokio::test]
async fn lookups_use_embedded_catalogs_and_stop_after_previous_errors() {
    let rules = "tax exists:taxes,id\ncode exists:municipalities,codefacturador\nkind exists:type_documents,code\nplan nullable|integer|exists:type_plans,id\ndoc exists:type_documents,id";
    assert_eq!(
        errors(
            rules,
            json!({"tax": 1, "code": "12601", "kind": "91", "plan": null, "doc": "4"})
        )
        .await,
        Value::Null
    );
    let reported = errors(
        rules,
        json!({"tax": 999, "code": "x", "kind": "77", "plan": "x", "doc": [1]}),
    )
    .await;
    assert_eq!(reported["tax"], json!(["tax es inválido."]));
    assert_eq!(reported["code"], json!(["code es inválido."]));
    assert_eq!(reported["kind"], json!(["kind es inválido."]));
    assert_eq!(reported["plan"], json!(["plan debe ser un número entero."]));
    assert_eq!(reported["doc"], json!(["doc es inválido."]));
    for (table, id) in [
        ("countries", 1),
        ("credit_note_discrepancy_responses", 1),
        ("debit_note_discrepancy_responses", 1),
        ("discounts", 1),
        ("events", 1),
        ("languages", 1),
        ("municipalities", 1),
        ("payment_forms", 1),
        ("payment_methods", 10),
        ("prepaid_payment_types", 1),
        ("reference_prices", 1),
        ("type_currencies", 35),
        ("type_discounts", 1),
        ("type_document_identifications", 6),
        ("type_environments", 2),
        ("type_generation_transmitions", 1),
        ("type_item_identifications", 4),
        ("type_liabilities", 14),
        ("type_operations", 10),
        ("type_organizations", 1),
        ("type_regimes", 1),
        ("type_rejections", 1),
        ("unit_measures", 70),
    ] {
        assert_eq!(
            errors(&format!("id exists:{table},id"), json!({"id": id})).await,
            Value::Null,
            "{table}"
        );
    }
}

#[tokio::test]
async fn database_lookups_fail_closed_when_the_database_is_unreachable() {
    let rules = "admin exists:administrators,id\nmail unique:administrators,email\nplan exists:type_plans,id\nname unique:type_plans,name\nwho exists:administrators,email";
    let reported = errors(
        rules,
        json!({"admin": 1, "mail": "a@b.co", "plan": 0, "name": "x", "who": "a@b.co"}),
    )
    .await;
    assert_eq!(reported["admin"], json!(["admin es inválido."]));
    assert_eq!(reported["plan"], json!(["plan es inválido."]));
    assert!(reported.get("mail").is_none());
}

#[tokio::test]
async fn custom_messages_and_dian_check_digits() {
    let rules = Rules::parse("customer.dv dian_dv:customer.nit|digits:1", &[])
        .with_messages(&[("customer.dv.digits", "Un solo dígito.")]);
    let database = pool();
    let lookup = Lookup {
        database: &database,
    };
    assert!(
        validate(
            &json!({"customer": {"nit": "900123456", "dv": "8"}}),
            &rules,
            &lookup
        )
        .await
        .is_ok()
    );
    let reported = validate(
        &json!({"customer": {"nit": "900123456", "dv": "77"}}),
        &rules,
        &lookup,
    )
    .await
    .expect_err("invalid");
    assert_eq!(
        reported.fields(),
        json!({"customer.dv": ["Error, el digito de verificacion no es valido para este NIT.", "Un solo dígito."]})
    );
    assert_eq!(nit_check_digit("900123456"), Some(8));
    assert_eq!(nit_check_digit(" "), None);
    assert_eq!(nit_check_digit("4"), Some(1));
    assert_eq!(nit_check_digit("1234567890123456"), None);
    assert_eq!(nit_check_digit("90012345A"), None);
    assert_eq!(nit_check_digit("800197268"), Some(4));
    assert_eq!(nit_check_digit("12"), Some(9));
    assert_eq!(nit_check_digit("1"), Some(8));
    assert_eq!(nit_check_digit(" 6 "), Some(4));
    assert_eq!(nit_check_digit("860001022"), Some(7));
    assert_eq!(nit_check_digit(""), None);
    assert_eq!(nit_check_digit("90012x"), None);
    assert_eq!(nit_check_digit(&"9".repeat(16)), None);
}

#[test]
fn placeholders_drop_rules_without_values_and_display_names_follow_laravel() {
    let rules = Rules::parse(
        "date nullable|after_or_equal:{from}|before_or_equal:{to}\nIDSoftware required",
        &[("from", Some("2019-01-01")), ("to", None)],
    );
    let listed: Vec<(String, usize)> = rules
        .iter()
        .map(|(field, list)| (field.to_owned(), list.len()))
        .collect();
    assert_eq!(
        listed,
        [("date".to_owned(), 2), ("IDSoftware".to_owned(), 1)]
    );
    assert_eq!(
        super::messages::attribute_name("IDSoftware", false),
        "i d software"
    );
    for (field, label) in [
        ("name", "nombre"),
        ("email", "correo electrónico"),
        ("password", "contraseña"),
        ("address", "dirección"),
        ("phone", "teléfono"),
        ("description", "descripción"),
        ("date", "fecha"),
        ("time", "hora"),
        ("message", "mensaje"),
    ] {
        assert_eq!(super::messages::attribute_name(field, false), label);
    }
    assert_eq!(
        super::messages::line("resolution_setting", super::messages::Kind::Text),
        "La resolución no está configurada."
    );
    assert_eq!(
        super::messages::line("unique", super::messages::Kind::Text),
        "El campo :attribute ya ha sido registrado."
    );
    assert_eq!(
        super::messages::attribute_name("k_supplement.FctConvCop", false),
        "k supplement. fct conv cop"
    );
    assert_eq!(get(&json!({"a": [{"b": 1}]}), "a.0.b"), Some(&json!(1)));
    assert_eq!(get(&json!({"a": 1}), "a.b"), None);
}

#[test]
#[should_panic(expected = "validation rule sometimes is not supported")]
fn unknown_rules_are_programming_errors() {
    let _ = Rules::parse("field sometimes", &[]);
}

#[test]
fn rules_keep_their_laravel_names() {
    assert_eq!(super::Rule::Nullable.name(), "nullable");
    assert_eq!(
        super::Rule::Unique("administrators".to_owned(), "email".to_owned()).name(),
        "unique"
    );
    assert_eq!(
        super::Rule::ResolutionSetting(vec!["1".to_owned()]).name(),
        "resolution_setting"
    );
    let parsed = Rules::parse("resolution resolution_setting:1,2", &[]);
    let listed: Vec<&super::Rule> = parsed.iter().flat_map(|(_, list)| list.iter()).collect();
    assert_eq!(
        listed,
        [&super::Rule::ResolutionSetting(vec![
            "1".to_owned(),
            "2".to_owned()
        ])]
    );
}

#[tokio::test]
async fn every_embedded_catalog_answers_existence_checks() {
    let checks = [
        ("municipalities", "codefacturador", json!("12601")),
        ("countries", "code_like", json!("CO")),
        ("countries", "id", json!(46)),
        ("credit_note_discrepancy_responses", "id", json!(1)),
        ("debit_note_discrepancy_responses", "id", json!(1)),
        ("discounts", "id", json!(1)),
        ("events", "id", json!(1)),
        ("languages", "id", json!(79)),
        ("municipalities", "id", json!(1)),
        ("payment_forms", "id", json!(1)),
        ("payment_methods", "id", json!(10)),
        ("prepaid_payment_types", "id", json!(1)),
        ("reference_prices", "id", json!(1)),
        ("taxes", "id", json!(1)),
        ("type_currencies", "id", json!(35)),
        ("type_discounts", "id", json!(1)),
        ("type_document_identifications", "id", json!(6)),
        ("type_documents", "code", json!("01")),
        ("type_documents", "id", json!(1)),
        ("type_environments", "id", json!(1)),
        ("type_generation_transmitions", "id", json!(1)),
        ("type_item_identifications", "id", json!(4)),
        ("type_liabilities", "id", json!(14)),
        ("type_operations", "id", json!(10)),
        ("type_organizations", "id", json!(1)),
        ("type_regimes", "id", json!(1)),
        ("type_rejections", "id", json!(1)),
        ("unit_measures", "id", json!(70)),
    ];
    let database = pool();
    let lookup = Lookup {
        database: &database,
    };
    for (table, column, value) in checks {
        let rules = Rules::parse(&format!("field exists:{table},{column}"), &[]);
        assert!(
            validate(&json!({"field": value}), &rules, &lookup)
                .await
                .is_ok(),
            "{table}.{column}"
        );
    }
    assert_eq!(
        normalized(json!({"password": String::new()}), ""),
        json!({"password": null})
    );
}
