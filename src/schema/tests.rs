#[test]
fn migrations_keep_the_identity_recorded_by_earlier_releases() {
    let recorded: Vec<(i64, String, String)> = dian_db::MIGRATOR
        .iter()
        .take(2)
        .map(|migration| {
            (
                migration.version,
                migration.description.to_string(),
                crate::access::hex(&migration.checksum),
            )
        })
        .collect();
    assert_eq!(
        recorded,
        [
            (
                1,
                "apidian".to_owned(),
                "316be312eb5505d70f2e8548cc06d45ae9f5d8b4635c8a9e01f64a04ef88e46da9f55417615b0b8ec81a42a1f8fc8408".to_owned()
            ),
            (
                2,
                "webhooks".to_owned(),
                "5d3452ebef6509cd47467124d8567ef7ff840757c6361952d9ef0669b1871c0d1c34439891315f9e2740e3e95180442f".to_owned()
            ),
        ]
    );
}
