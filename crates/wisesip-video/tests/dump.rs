//! The capture hook: a stream can write the pictures it receives, as Annex B, to a writer.

use std::io::{self, Write};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use wisesip_video::{Camera, VideoStream, VideoStreamConfig};

/// A writer whose bytes the test can read after the stream took it.
#[derive(Clone, Default)]
struct Shared(Arc<Mutex<Vec<u8>>>);

impl Write for Shared {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().expect("lock").extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The NAL units of an Annex B stream with four-byte start codes, split at the codes.
fn split(annex_b: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut at = 0;
    let mut i = 0;
    while i + 4 <= annex_b.len() {
        if annex_b[i..i + 4] == [0, 0, 0, 1] {
            if i > at {
                out.push(&annex_b[at..i]);
            }
            i += 4;
            at = i;
        } else {
            i += 1;
        }
    }
    out.push(&annex_b[at..]);
    out
}

#[test]
fn a_stream_with_a_dump_writes_the_received_picture_as_annex_b_with_its_parameter_sets() {
    let start = Instant::now();
    let mut sender =
        VideoStream::new(VideoStreamConfig::new(96, 1, "a@test"), start).expect("sender");
    let mut receiver =
        VideoStream::new(VideoStreamConfig::new(96, 2, "b@test"), start).expect("receiver");
    let dump = Shared::default();
    receiver.dump_received(Box::new(dump.clone()));

    for packet in sender.send_frame(&Camera::frame(0)).expect("send") {
        receiver.handle_rtp(&packet, start).expect("receive");
    }

    let bytes = dump.0.lock().expect("lock").clone();
    assert_eq!(&bytes[..4], &[0, 0, 0, 1]);
    let types: Vec<u8> = split(&bytes).iter().map(|nal| nal[0] & 0x1f).collect();
    assert_eq!(types, [7, 8, 5], "SPS, PPS, IDR slice");
    assert_eq!(receiver.stats().frames_decoded, 1);
}
