#![no_main]

use libfuzzer_sys::fuzz_target;
use wisesip_h264::Decoder;
use wisesip_h264::nal::NalIter;

fuzz_target!(|data: &[u8]| {
    let mut decoder = Decoder::new();
    let mut saw_nal = false;
    for nal in NalIter::new(data) {
        saw_nal = true;
        let _ = decoder.decode_nal(nal.as_bytes());
        while decoder.next_frame().is_some() {}
    }
    if !saw_nal {
        let _ = decoder.decode_nal(data);
        while decoder.next_frame().is_some() {}
    }
    decoder.flush();
    while decoder.next_frame().is_some() {}
});
