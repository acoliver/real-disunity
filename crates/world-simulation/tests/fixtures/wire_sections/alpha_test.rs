#[test]
fn alpha_reader_skips_beta_sibling() {
    let bytes = crate::encode_frame(41, 73);
    assert_eq!(crate::sections::alpha::decode(&bytes), 41);
}
