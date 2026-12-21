//! The fixed-depth jitter buffer: 60 ms deep, 20 ms frames, driven by a fake clock.
use std::time::{Duration, Instant};
use wisesip_rtp::{JitterBuffer, Playout, PushOutcome};

const FRAME: Duration = Duration::from_millis(20);

fn buffer() -> JitterBuffer {
    JitterBuffer::new(Duration::from_millis(60), FRAME, 8000)
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// The payload of packet `n` is its number.
fn payload(n: u16) -> Vec<u8> {
    vec![n as u8]
}

/// Run the buffer on a 20 ms playout tick for `ticks` ticks from `t0`. `arrivals` are
/// (arrival offset in ms, sequence number); packet n carries timestamp n * 160. Returns what
/// each tick played ('.' not started, '-' missing, else the packet number) and each push
/// outcome in arrival order.
fn play(
    buffer: &mut JitterBuffer,
    t0: Instant,
    arrivals: &[(u64, u16)],
    ticks: u64,
) -> (String, Vec<PushOutcome>) {
    let mut arrivals = arrivals.to_vec();
    arrivals.sort_by_key(|(at, _)| *at);
    let mut pending = arrivals.into_iter().peekable();
    let mut played = Vec::new();
    let mut outcomes = Vec::new();
    for tick in 0..ticks {
        let now = t0 + FRAME * tick as u32;
        // Everything that arrived up to this tick, the tick's own instant included.
        while let Some((at, sequence)) = pending.next_if(|(at, _)| t0 + ms(*at) <= now) {
            let timestamp = u32::from(sequence) * 160;
            outcomes.push(buffer.push(sequence, timestamp, payload(sequence), t0 + ms(at)));
        }
        played.push(match buffer.pop(now) {
            Playout::NotStarted => ".".to_string(),
            Playout::Missing => "-".to_string(),
            Playout::Frame(p) => p[0].to_string(),
        });
    }
    (played.join(" "), outcomes)
}

#[test]
fn playout_starts_60_ms_after_the_first_packet_and_keeps_that_delay() {
    let t0 = Instant::now();
    let arrivals: Vec<(u64, u16)> = (0..6).map(|n| (u64::from(n) * 20, n)).collect();
    let (played, outcomes) = play(&mut buffer(), t0, &arrivals, 9);
    assert_eq!(played, ". . . 0 1 2 3 4 5");
    assert!(outcomes.iter().all(|o| *o == PushOutcome::Queued));
}

#[test]
fn a_packet_that_overtakes_its_predecessor_inside_the_window_plays_in_order() {
    let t0 = Instant::now();
    // 3 arrives on time; 2 is 25 ms late, still before its playout at 100 ms.
    let arrivals = [(0, 0), (20, 1), (60, 3), (65, 2), (80, 4)];
    let (played, outcomes) = play(&mut buffer(), t0, &arrivals, 8);
    assert_eq!(played, ". . . 0 1 2 3 4");
    assert!(outcomes.iter().all(|o| *o == PushOutcome::Queued));
}

#[test]
fn a_packet_that_arrives_after_its_playout_time_is_late_and_its_slot_played_missing() {
    let t0 = Instant::now();
    // 2 should play at 100 ms and arrives at 105 ms.
    let arrivals = [(0, 0), (20, 1), (60, 3), (105, 2), (80, 4)];
    let (played, outcomes) = play(&mut buffer(), t0, &arrivals, 8);
    assert_eq!(played, ". . . 0 1 - 3 4");
    assert_eq!(
        outcomes,
        [
            PushOutcome::Queued,
            PushOutcome::Queued,
            PushOutcome::Queued,
            PushOutcome::Queued,
            PushOutcome::Late
        ]
    );
}

#[test]
fn a_lost_packet_plays_as_one_missing_frame() {
    let t0 = Instant::now();
    let arrivals = [(0, 0), (20, 1), (60, 3), (80, 4)];
    let (played, _) = play(&mut buffer(), t0, &arrivals, 8);
    assert_eq!(played, ". . . 0 1 - 3 4");
}

#[test]
fn a_repeated_packet_is_a_duplicate_and_plays_once() {
    let t0 = Instant::now();
    let arrivals = [(0, 0), (20, 1), (21, 1), (40, 2)];
    let (played, outcomes) = play(&mut buffer(), t0, &arrivals, 6);
    assert_eq!(played, ". . . 0 1 2");
    assert_eq!(outcomes[2], PushOutcome::Duplicate);
}

#[test]
fn sequence_numbers_and_timestamps_wrapping_keep_the_order() {
    let t0 = Instant::now();
    let mut buffer = buffer();
    let start_ts = u32::MAX - 2 * 160 + 1;
    let mut played = Vec::new();
    for tick in 0..9u32 {
        let now = t0 + FRAME * tick;
        if tick < 6 {
            // Sequences 65534, 65535, 0, 1, 2, 3; the timestamp wraps on the third packet.
            let sequence = 65_534u16.wrapping_add(tick as u16);
            let timestamp = start_ts.wrapping_add(tick * 160);
            assert_eq!(
                buffer.push(sequence, timestamp, vec![tick as u8], now),
                PushOutcome::Queued
            );
        }
        if let Playout::Frame(p) = buffer.pop(now) {
            played.push(p[0]);
        }
    }
    assert_eq!(played, [0, 1, 2, 3, 4, 5]);
}

#[test]
fn a_timestamp_jump_of_more_than_a_second_restarts_playout() {
    let t0 = Instant::now();
    let mut buffer = buffer();
    buffer.push(0, 0, payload(0), t0);
    assert_eq!(buffer.pop(t0 + ms(60)), Playout::Frame(payload(0)));
    // The sender starts over far away: nothing plays until the new stream is 60 ms deep.
    let jump = t0 + ms(80);
    assert_eq!(
        buffer.push(1, 100_000, payload(7), jump),
        PushOutcome::Queued
    );
    assert_eq!(buffer.pop(jump), Playout::NotStarted);
    assert_eq!(buffer.pop(jump + ms(40)), Playout::NotStarted);
    assert_eq!(buffer.pop(jump + ms(60)), Playout::Frame(payload(7)));
    // A jump backwards does the same.
    let back = jump + ms(80);
    assert_eq!(buffer.push(2, 160, payload(9), back), PushOutcome::Queued);
    assert_eq!(buffer.pop(back + ms(59)), Playout::NotStarted);
    assert_eq!(buffer.pop(back + ms(60)), Playout::Frame(payload(9)));
}

#[test]
fn a_marked_packet_restarts_playout_whatever_the_gap() {
    let t0 = Instant::now();
    let mut buffer = buffer();
    buffer.push(0, 0, payload(0), t0);
    // Ten frames play; the next expected timestamp is 1600.
    for tick in 3..13 {
        buffer.pop(t0 + ms(tick * 20));
    }
    // An unmarked packet from the place already played is late.
    assert_eq!(
        buffer.push_marked(1, 160, false, payload(1), t0 + ms(260)),
        PushOutcome::Late
    );
    // A marked one, at the same timestamp, starts a new stream: it waits its 60 ms and plays.
    let now = t0 + ms(280);
    assert_eq!(
        buffer.push_marked(2, 160, true, payload(2), now),
        PushOutcome::Queued
    );
    assert_eq!(buffer.pop(now + ms(40)), Playout::NotStarted);
    assert_eq!(buffer.pop(now + ms(60)), Playout::Frame(payload(2)));
    // A marked packet a few frames ahead does the same, and unmarked ones then follow it.
    let later = now + ms(100);
    assert_eq!(
        buffer.push_marked(3, 640, true, payload(3), later),
        PushOutcome::Queued
    );
    assert_eq!(
        buffer.push_marked(4, 800, false, payload(4), later + ms(20)),
        PushOutcome::Queued
    );
    assert_eq!(buffer.pop(later + ms(60)), Playout::Frame(payload(3)));
    assert_eq!(buffer.pop(later + ms(80)), Playout::Frame(payload(4)));
}

#[test]
fn a_peer_that_marks_every_packet_is_played_like_one_that_marks_none() {
    let t0 = Instant::now();
    let mut buffer = buffer();
    let mut played = Vec::new();
    for tick in 0..9u64 {
        let now = t0 + ms(tick * 20);
        if tick < 6 {
            let n = tick as u16;
            let outcome = buffer.push_marked(n, u32::from(n) * 160, true, payload(n), now);
            assert_eq!(outcome, PushOutcome::Queued);
        }
        played.push(buffer.pop(now));
    }
    let expected: Vec<Playout> = [
        None,
        None,
        None,
        Some(0),
        Some(1),
        Some(2),
        Some(3),
        Some(4),
        Some(5),
    ]
    .into_iter()
    .map(|n| n.map_or(Playout::NotStarted, |n| Playout::Frame(payload(n))))
    .collect();
    assert_eq!(played, expected);
}

#[test]
fn a_duplicate_of_a_marked_packet_does_not_throw_the_queue_away() {
    let t0 = Instant::now();
    let mut buffer = buffer();
    for n in 0..3u16 {
        buffer.push_marked(
            n,
            u32::from(n) * 160,
            n == 0,
            payload(n),
            t0 + ms(u64::from(n) * 20),
        );
    }
    // Packet 1 again, with the marker this time.
    assert_eq!(
        buffer.push_marked(1, 160, true, payload(1), t0 + ms(50)),
        PushOutcome::Duplicate
    );
    assert_eq!(buffer.pop(t0 + ms(60)), Playout::Frame(payload(0)));
    assert_eq!(buffer.pop(t0 + ms(80)), Playout::Frame(payload(1)));
    assert_eq!(buffer.pop(t0 + ms(100)), Playout::Frame(payload(2)));
}

#[test]
fn reset_empties_the_buffer() {
    let t0 = Instant::now();
    let mut buffer = buffer();
    buffer.push(0, 0, payload(0), t0);
    buffer.reset();
    assert_eq!(buffer.pop(t0 + ms(60)), Playout::NotStarted);
}

/// Plays `ticks` ticks of a stream of one packet per 20 ms. `arrival(n)` is when packet n arrives, in microseconds from the
/// start. Returns the number of the packet each tick played.
fn play_long(ticks: u32, arrival: impl Fn(u64) -> u64) -> Vec<Option<u32>> {
    let t0 = Instant::now();
    let mut buffer = buffer();
    let mut arrivals: Vec<(u64, u32)> = (0..ticks).map(|n| (arrival(n.into()), n)).collect();
    arrivals.sort_unstable();
    let mut pending = arrivals.into_iter().peekable();
    (0..ticks)
        .map(|tick| {
            let now = u64::from(tick) * 20_000;
            while let Some((at, n)) = pending.next_if(|(at, _)| *at <= now) {
                let at = t0 + Duration::from_micros(at);
                buffer.push(n as u16, n * 160, n.to_be_bytes().to_vec(), at);
            }
            match buffer.pop(t0 + Duration::from_micros(now)) {
                Playout::Frame(p) => Some(u32::from_be_bytes(p.try_into().unwrap())),
                _ => None,
            }
        })
        .collect()
}

fn silent(played: &[Option<u32>]) -> usize {
    played.iter().filter(|p| p.is_none()).count()
}

#[test]
fn a_delay_that_grows_and_stays_costs_a_short_pause_not_the_rest_of_the_call() {
    // From packet 150 (3 s) on, everything comes 100 ms later than before.
    let played = play_long(1000, |n| n * 20_000 + if n < 150 { 0 } else { 100_000 });
    assert_eq!(silent(&played[3..150]), 0);
    // Half a second later it plays again, every packet, 60 ms after it arrived (160 ms after it was sent).
    assert_eq!(played[180..], (172..992).map(Some).collect::<Vec<_>>());
}

#[test]
fn a_sender_whose_clock_is_a_little_slower_stays_audible_in_a_long_call() {
    // 100 ppm slower: after half an hour the packets come 180 ms later than our ticks.
    let played = play_long(90_000, |n| n * 20_002);
    for (second, ticks) in played.chunks(50).enumerate().skip(1) {
        assert!(
            silent(ticks) <= 20,
            "second {second}: {} of 50 silent",
            silent(ticks)
        );
    }
    // Two pauses, and the few packets that came late before each.
    assert!(silent(&played) <= 40, "{} silent", silent(&played));
}

#[test]
fn a_burst_after_one_stall_does_not_add_to_the_delay() {
    // Nothing arrives between 3 s and 3.3 s, then all of it at once.
    let played = play_long(500, |n| {
        let at = n * 20_000;
        if (3_000_000..3_300_000).contains(&at) {
            3_300_000
        } else {
            at
        }
    });
    assert_eq!(played[200..], (197..497).map(Some).collect::<Vec<_>>());
}

#[test]
fn a_late_packet_now_and_then_does_not_add_to_the_delay() {
    // Every tenth packet comes 100 ms late: five a second.
    let played = play_long(1000, |n| n * 20_000 + if n % 10 == 5 { 100_000 } else { 0 });
    assert_eq!(played[999], Some(996));
}

#[test]
fn one_straggler_among_late_packets_does_not_set_the_delay() {
    // From packet 150 on all come 100 ms later, packet 152 half a second later.
    let played = play_long(1000, |n| {
        n * 20_000
            + match n {
                0..150 => 0,
                152 => 250_000,
                _ => 100_000,
            }
    });
    assert_eq!(played[999], Some(991));
}

#[test]
fn a_straggler_after_the_pause_does_not_add_to_the_delay_again() {
    // From packet 150 on all come 100 ms later; packet 162 comes 300 ms later, when playout has just paused.
    let played = play_long(500, |n| {
        n * 20_000
            + match n {
                0..150 => 0,
                162 => 300_000,
                _ => 100_000,
            }
    });
    assert_eq!(played[400], Some(392));
}

/// Plays 10 s of packets that come in time, and once more `copy_after` ticks later. Returns what the last tick played.
fn last_with_copies(copy_after: u32) -> Playout {
    let t0 = Instant::now();
    let mut buffer = buffer();
    let mut last = Playout::NotStarted;
    for tick in 0..500u32 {
        let now = t0 + FRAME * tick;
        buffer.push(tick as u16, tick * 160, payload(tick as u16), now);
        if let Some(n) = tick.checked_sub(copy_after) {
            buffer.push(n as u16, n * 160, payload(n as u16), now);
        }
        last = buffer.pop(now);
    }
    last
}

#[test]
fn late_copies_of_played_packets_do_not_add_to_the_delay() {
    // The network brings every packet once more, 200 ms later, or 900 ms.
    assert_eq!(last_with_copies(10), Playout::Frame(payload(496)));
    assert_eq!(last_with_copies(45), Playout::Frame(payload(496)));
}

#[test]
fn a_copy_of_a_late_packet_is_not_late_once_more() {
    // Five packets a second come 100 ms late, and each of them once more 20 ms after that.
    let t0 = Instant::now();
    let mut buffer = buffer();
    let mut last = Playout::NotStarted;
    for tick in 0..500u32 {
        let now = t0 + FRAME * tick;
        for n in tick.saturating_sub(6)..=tick {
            let late = n % 10 == 5;
            if (!late && n == tick) || (late && (n + 5 == tick || n + 6 == tick)) {
                buffer.push(n as u16, n * 160, payload(n as u16), now);
            }
        }
        last = buffer.pop(now);
    }
    assert_eq!(last, Playout::Frame(payload(496)));
}

/// `late` are the packets that come 100 ms late; returns whether the delay was longer 2 s after the last of them.
fn delay_grew(late: &[u64]) -> bool {
    let end = late[late.len() - 1] as u32 + 100;
    let played = play_long(end + 1, |n| {
        n * 20_000 + if late.contains(&n) { 100_000 } else { 0 }
    });
    played[end as usize] != Some(end - 3)
}

#[test]
fn the_delay_grows_when_packets_came_late_before_ten_ticks_of_one_second() {
    let every = |step: usize, count: usize| (100..).step_by(step).take(count).collect::<Vec<u64>>();
    assert!(delay_grew(&every(1, 10)));
    assert!(!delay_grew(&every(1, 9)));
    // Ten within 46 ticks, and ten over 55.
    assert!(delay_grew(&every(5, 10)));
    assert!(!delay_grew(&every(6, 10)));
}

#[test]
fn an_added_delay_goes_away_once_the_network_is_steady_again() {
    // For half a second packets come 200 ms late, then in time again.
    let played = play_long(2000, |n| {
        n * 20_000 + if (150..175).contains(&n) { 200_000 } else { 0 }
    });
    assert_eq!(played[400], Some(387), "the delay was added");
    assert_eq!(played[1150], Some(1137), "ten seconds and more");
    assert_eq!(played[1999], Some(1996), "and is gone");
    assert_eq!(played[1200], Some(1197), "within twenty seconds");
    assert_eq!(silent(&played[200..]), 0);
}

#[test]
fn an_added_delay_stays_while_packets_still_need_it() {
    // From 3 s on every fiftieth packet comes in time, the others 100 ms later.
    let played = play_long(3000, |n| {
        n * 20_000 + if n < 150 || n % 50 == 0 { 0 } else { 100_000 }
    });
    assert_eq!(silent(&played[200..]), 0);
    assert_eq!(played[2999], Some(2991));
}

#[test]
fn a_delay_playout_started_with_is_kept() {
    // The first second takes 100 ms, the rest no time: playout added nothing, so it skips nothing.
    let played = play_long(1500, |n| n * 20_000 + if n < 50 { 100_000 } else { 0 });
    assert_eq!(played[8..], (0..1492).map(Some).collect::<Vec<_>>());
}

#[test]
fn copies_of_packets_that_were_skipped_do_not_add_the_delay_again() {
    // From 3 s to 10 s packets take 200 ms longer, and every packet comes once more 400 ms after it was due.
    let t0 = Instant::now();
    let mut buffer = buffer();
    let due = |n: u32| n + if (150..500).contains(&n) { 10 } else { 0 };
    let mut played = Vec::new();
    for tick in 0..4000u32 {
        let now = t0 + FRAME * tick;
        for n in tick.saturating_sub(40)..=tick {
            if due(n) == tick || due(n) + 20 == tick {
                buffer.push(n as u16, n * 160, n.to_be_bytes().to_vec(), now);
            }
        }
        played.push(match buffer.pop(now) {
            Playout::Frame(p) => Some(u32::from_be_bytes(p.try_into().unwrap())),
            _ => None,
        });
    }
    assert_eq!(played[1600..], (1597..3997).map(Some).collect::<Vec<_>>());
}
