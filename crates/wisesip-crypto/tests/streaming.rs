use proptest::prelude::*;
use wisesip_crypto::{Md5, Sha256, md5, sha256};

/// Input plus up to 8 split points (each reduced modulo len + 1 when used).
fn input_and_splits() -> impl Strategy<Value = (Vec<u8>, Vec<usize>)> {
    (
        proptest::collection::vec(any::<u8>(), 0..600),
        proptest::collection::vec(any::<usize>(), 0..8),
    )
}

fn chunks<'a>(data: &'a [u8], splits: &[usize]) -> Vec<&'a [u8]> {
    let mut points: Vec<usize> = splits.iter().map(|s| s % (data.len() + 1)).collect();
    points.sort_unstable();
    let mut out = Vec::new();
    let mut prev = 0;
    for p in points {
        out.push(&data[prev..p]);
        prev = p;
    }
    out.push(&data[prev..]);
    out
}

proptest! {
    #[test]
    fn md5_streaming_equals_one_shot((data, splits) in input_and_splits()) {
        let mut h = Md5::new();
        for c in chunks(&data, &splits) { h.update(c); }
        prop_assert_eq!(h.finalize(), md5(&data));
    }

    #[test]
    fn sha256_streaming_equals_one_shot((data, splits) in input_and_splits()) {
        let mut h = Sha256::new();
        for c in chunks(&data, &splits) { h.update(c); }
        prop_assert_eq!(h.finalize(), sha256(&data));
    }
}
