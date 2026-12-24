//! A key of a call leaves nothing in memory where it was.
use std::mem::{MaybeUninit, size_of};
use wisesip_sdp::InlineKey;

/// The bytes at the place of `key` after it was dropped there.
fn after_drop(key: InlineKey) -> [u8; size_of::<InlineKey>()] {
    // 16 bytes and 14 with an alignment of one: there is no padding.
    const { assert!(size_of::<InlineKey>() == 30) };
    let mut place = MaybeUninit::new(key);
    // SAFETY: the key is there, is dropped once, and is not used as a key after that. Its place is
    // still ours, and bytes that were written stay initialized.
    unsafe {
        place.assume_init_drop();
        place.as_ptr().cast::<[u8; 30]>().read_volatile()
    }
}

#[test]
fn a_dropped_key_and_its_clone_are_wiped() {
    let key = InlineKey {
        master_key: [0xAB; 16],
        master_salt: [0xCD; 14],
    };
    let clone = key.clone();
    assert_eq!(after_drop(key), [0; 30]);
    assert_eq!(clone.master_key, [0xAB; 16]);
    assert_eq!(after_drop(clone), [0; 30]);
}
