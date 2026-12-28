#![no_std]

use inline_blob::blob;

blob!(pub static LICENSE, "../LICENSE-MPL");
blob!(static SAME, concat!(env!("CARGO_MANIFEST_DIR"), "/LICENSE-MPL"),);
const LEN: usize = LICENSE.len();

#[test]
fn static_array() {
    let bytes: &'static [u8; LEN] = &LICENSE;
    assert!(bytes.starts_with(b"Mozilla Public License"));
    assert_eq!(bytes, SAME.as_slice());
}
