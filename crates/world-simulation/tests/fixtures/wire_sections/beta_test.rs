#[test]
fn beta_reader_skips_alpha_sibling() {
    let bytes = crate::encode_frame(41, 73);
    assert_eq!(crate::sections::beta::decode(&bytes), 73);
}
