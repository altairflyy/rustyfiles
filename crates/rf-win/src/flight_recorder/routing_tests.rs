//! Synthetic input only. These tests do not start a worker or install any hooks.
use super::*;
use std::io::Write;

fn last(events: &[Event]) -> Option<u64> {
    findings(events).last().map(|f| f.last_seq)
}

#[test]
fn routing_scan_observes_decisions_during_checkpoint_write() {
    // Deterministically interleave a producer with JSON output of the already
    // captured events. No dependence on sleep, scheduling or filesystem speed.
    struct Writer<'a>(&'a Recorder, bool);
    impl Write for Writer<'_> {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if !self.1 {
                self.0.push(Kind::HookDecision, [9, 7, 0, 0], 1);
                self.1 = true;
            }
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    for capacity in [4, 63, 64, 65, CAPACITY] {
        let r = Recorder::new(capacity);
        r.push(Kind::HookDecision, [9, 3, 0, 0], 1);
        let checkpoint = r.snapshot().0;
        serde_json::to_writer(Writer(&r, false), &checkpoint).unwrap();
        assert_eq!(last(&checkpoint), None);
        assert_eq!(last(&r.snapshot().0), Some(2));
        assert_eq!(last(&r.routing_events()), Some(2));
    }
}

#[test]
fn routing_scan_matches_full_scan_through_wrap_and_contention() {
    for capacity in [16, 63, 64, 65, 256] {
        let r = Recorder::new(capacity);
        for n in 0..(2 * capacity) {
            for kind in [Kind::GlassFrame, Kind::Listing, Kind::Navigation] {
                r.push(kind, [0; 4], 1);
            }
            let flags = [3, 7, 3, 2051, 7][n % 5];
            r.push(Kind::HookDecision, [9, flags, 0, 0], 1);
        }
        for busy in [0, 1, capacity - 1] {
            assert!(r.slots[busy].claim());
            let full = r.snapshot().0;
            let routing = r.routing_events();
            r.slots[busy].release();
            if capacity < LANES * 16 {
                assert_eq!(routing.len(), full.len());
            } else {
                assert!(routing.iter().all(|e| e.event == "hook_decision"));
            }
            assert_eq!(
                serde_json::to_vec(&findings(&full)).unwrap(),
                serde_json::to_vec(&findings(&routing)).unwrap()
            );
        }
    }
}

// cargo test --release -p rf-win benchmark_routing_scan -- --ignored --nocapture --test-threads=1
// Exercise the real save path, not a null sink. No timing assertion: results
// depend on the machine, filesystem and current load.
#[test]
#[ignore = "opt-in paired checkpoint benchmark, uses a temporary synthetic report"]
fn benchmark_routing_scan() {
    // Midpoints of the middle two samples in each half and in the full sample.
    fn quartiles(mut values: Vec<u128>) -> (u128, u128, u128) {
        values.sort_unstable();
        let mid = |i: usize| (values[i - 1] + values[i]) / 2;
        let q = values.len() / 4;
        (mid(q), mid(2 * q), mid(3 * q))
    }
    let r = Recorder::new(CAPACITY);
    let kinds = [
        Kind::Posted,
        Kind::GlassFrame,
        Kind::Listing,
        Kind::Navigation,
    ];
    for i in 0..CAPACITY {
        r.push(kinds[i % kinds.len()], [i as u64, 0, 0, 0], 10);
    }
    r.push(Kind::HookDecision, [9, 3, 0, 0], 1);
    r.push(Kind::HookDecision, [9, 7, 0, 0], 1);
    assert_eq!(r.snapshot().0.len(), CAPACITY);
    assert_eq!(r.routing_events().len(), CAPACITY / LANES);

    let dir = std::env::temp_dir().join(format!("rf-scan-{}-{}", std::process::id(), r.unix_us));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join(format!("rolling-{}-{}.json",std::process::id(),r.unix_us));
    let run = |targeted: bool| {
        let start = Instant::now();
        save(&r, &path, "rolling").unwrap();
        let read = Instant::now();
        let seq = if targeted {
            last(&r.routing_events())
        } else {
            last(&r.snapshot().0)
        };
        let end = Instant::now();
        assert_eq!(seq, Some(CAPACITY as u64 + 2));
        ((end - start).as_micros(), (end - read).as_micros())
    };

    for targeted in [true, false, true, false] {
        run(targeted);
    }
    let mut full = Vec::new();
    let mut lane = Vec::new();
    let mut full_read = Vec::new();
    let mut lane_read = Vec::new();
    let mut ratios = Vec::new();
    let mut wins = 0;
    for i in 0..24 {
        let a = run(i % 2 != 0);
        let b = run(i % 2 == 0);
        let (old, new) = if i % 2 == 0 { (a, b) } else { (b, a) };
        full.push(old.0);
        lane.push(new.0);
        full_read.push(old.1);
        lane_read.push(new.1);
        ratios.push(new.0 * 10_000 / old.0.max(1));
        wins += usize::from(new.0 < old.0);
    }
    std::fs::remove_dir_all(dir).unwrap();
    println!("events={CAPACITY}, warmup=4, pairs=24 AB/BA; Q1/median/Q3 in us");
    println!(
        "save + scan: full={:?}, routing={:?}",
        quartiles(full),
        quartiles(lane)
    );
    println!(
        "scan only: full={:?}, routing={:?}",
        quartiles(full_read),
        quartiles(lane_read)
    );
    println!(
        "paired routing/full x10000={:?}, faster={wins}/24",
        quartiles(ratios)
    );
}
