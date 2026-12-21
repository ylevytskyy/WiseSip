#![no_main]

use libfuzzer_sys::fuzz_target;
use wisesip_rtp::h264::{Depacketizer, packetize};

fuzz_target!(|data: &[u8]| {
    // The first byte picks how the rest is cut into payloads (a length of 1 to 256), so FU-A
    // sequences and STAP-A packets can be reached; the payloads go to one depacketizer.
    let Some((&cut, rest)) = data.split_first() else {
        return;
    };
    let cut = usize::from(cut) + 1;
    let mut depacketizer = Depacketizer::new();
    for payload in rest.chunks(cut) {
        if let Ok(nals) = depacketizer.push(payload) {
            for nal in &nals {
                assert!(!nal.is_empty());
                // What we read must packetize and read back the same.
                if let Ok(payloads) = packetize(&[nal], 1200) {
                    let mut again = Depacketizer::new();
                    let mut out = Vec::new();
                    for p in &payloads {
                        out.extend(again.push(p).expect("our own payloads must parse"));
                    }
                    assert_eq!(&out, std::slice::from_ref(nal));
                }
            }
        }
    }
    // The whole input is also one payload.
    let _ = Depacketizer::new().push(data);
});
