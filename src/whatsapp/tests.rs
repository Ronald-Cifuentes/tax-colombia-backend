use super::colombian_number;

#[test]
fn numbers_get_the_colombian_prefix_once() {
    assert_eq!(colombian_number("300 123-4567"), "573001234567");
    assert_eq!(colombian_number("+57 300 123 4567"), "573001234567");
}
