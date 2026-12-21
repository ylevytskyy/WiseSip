#![no_main]

use libfuzzer_sys::fuzz_target;
use wisesip_sip::framing::{FrameError, StreamFramer};

fn frames(chunks: &[&[u8]]) -> Vec<Result<Vec<u8>, FrameError>> {
    let mut framer = StreamFramer::new(4096);
    let mut out = Vec::new();
    for chunk in chunks {
        framer.push(chunk);
        while let Some(frame) = framer.next_message() {
            out.push(frame);
        }
    }
    out
}

fuzz_target!(|data: &[u8]| {
    // The first byte picks where the stream is cut into two reads.
    let Some((cut, stream)) = data.split_first() else {
        return;
    };
    let cut = usize::from(*cut) * stream.len() / 256;
    let whole = frames(&[stream]);
    let split = frames(&[&stream[..cut], &stream[cut..]]);
    // The same messages come out however the stream is cut. (An oversized header is noticed
    // as soon as it is buffered, so only its position, not the messages before it, may move.)
    let messages = |all: &[Result<Vec<u8>, FrameError>]| -> Vec<Vec<u8>> {
        all.iter().filter_map(|f| f.clone().ok()).collect()
    };
    assert_eq!(messages(&whole), messages(&split));
    // Messages are contiguous pieces of the stream, apart from skipped keep-alives.
    let total: usize = messages(&whole).iter().map(Vec::len).sum();
    assert!(total <= stream.len());
    // At most one error, and it is the last thing reported.
    for all in [&whole, &split] {
        let errors = all.iter().filter(|f| f.is_err()).count();
        assert!(errors <= 1);
        assert!(errors == 0 || all.last().is_some_and(Result::is_err));
    }
});
