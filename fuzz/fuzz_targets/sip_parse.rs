#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(first) = wisesip_sip::parse(data) else {
        return;
    };
    // Typed accessors must not panic on whatever the parser let through.
    let h = first.headers();
    let _ = (h.via(), h.from(), h.to(), h.contact(), h.cseq(), h.content_length());
    let _ = (h.www_authenticate(), h.proxy_authenticate());
    // Anything that parses must survive serialize and parse unchanged.
    let second = wisesip_sip::parse(&first.to_bytes()).expect("serialized message must parse");
    assert_eq!(first, second);
});
