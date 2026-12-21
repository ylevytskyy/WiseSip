//! The shipped header is the contract of the specs, byte for byte, and the two library functions
//! it declares answer as it says.

use std::{collections::HashSet, ffi::CStr};

#[test]
fn the_shipped_header_is_a_byte_copy_of_the_contract() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let contract = std::fs::read(format!("{root}/specs/platform-sdks/abi-v2.h")).unwrap();
    let shipped = std::fs::read(format!("{}/include/wisesip.h", env!("CARGO_MANIFEST_DIR")))
        .expect("include/wisesip.h exists");
    assert!(
        contract == shipped,
        "include/wisesip.h differs from abi-v2.h"
    );
}

#[test]
fn the_library_reports_version_two() {
    assert_eq!(unsafe { wisesip::ws_abi_version() }, 2);
}

#[test]
fn the_eleven_statuses_have_distinct_sentences_and_others_are_unknown() {
    let text = |status: i32| {
        let ptr = unsafe { wisesip::ws_status_text(status) };
        assert!(!ptr.is_null());
        unsafe { CStr::from_ptr(ptr) }.to_str().unwrap().to_owned()
    };
    let sentences: Vec<String> = (0..=10).map(text).collect();
    assert!(
        sentences
            .iter()
            .all(|s| !s.is_empty() && s != "unknown status")
    );
    assert_eq!(sentences.iter().collect::<HashSet<_>>().len(), 11);
    assert_eq!(text(99), "unknown status");
    assert_eq!(text(-1), "unknown status");
}
