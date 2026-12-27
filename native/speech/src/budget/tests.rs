use super::{Clock, Ledger, BROKEN_USD};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Barrier;
use std::thread;

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir =
                std::env::temp_dir().join(format!("vayun-budget-{}-{id}", std::process::id()));
            match fs::create_dir(&dir) {
                Ok(()) => return Self(dir.join("ยอดเสียง.jsonl")),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("Cannot create ledger fixture: {e}"),
            }
        }
    }

    fn open(&self) -> Ledger {
        Ledger::new(Some(self.0.clone()))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
        let _ = fs::remove_dir(self.0.parent().unwrap());
    }
}

fn clock(seconds: f64) -> Clock {
    Clock {
        wall: 100_000.0 + seconds,
        mono: 10_000.0 + seconds,
    }
}

#[test]
fn memory_is_private_and_the_hour_includes_its_boundary() {
    let mut book = Ledger::new(None);
    book.add(clock(0.0), 0.125);
    assert!(book.reserve(clock(1.0), 0.25, 0.375));
    assert!(!book.reserve(clock(1.0), 0.125, 0.375));
    assert_eq!(Ledger::new(None).snapshot(clock(1.0)), (0.0, 0.0));
    assert_eq!(book.snapshot(clock(3600.0)), (0.375, 0.25));
    assert_eq!(book.snapshot(clock(3601.0)), (0.25, 0.25));
    assert_eq!(book.snapshot(clock(3602.0)), (0.0, 0.0));
}

#[test]
fn reopen_uses_monotonic_time_until_reboot_then_wall_time() {
    let file = Fixture::new();
    file.open().add(clock(0.0), 0.125);
    for wall in [90_000.0, 120_000.0] {
        let now = Clock {
            wall,
            mono: 10_001.0,
        };
        assert_eq!(file.open().snapshot(now), (0.125, 0.125));
    }
    for (wall, cost) in [(90_000.0, 0.125), (103_600.0, 0.125), (103_601.0, 0.0)] {
        let reboot = Clock { wall, mono: 2.0 };
        assert_eq!(file.open().snapshot(reboot), (cost, cost));
    }
}

#[test]
fn python_records_with_negative_monotonic_time_use_the_wall_clock() {
    let file = Fixture::new();
    fs::write(
        &file.0,
        concat!(
            "{\"at\": 96399.0, \"mono\": -1e9, \"usd\": 1.0}\r\n",
            "{\"at\": 96400, \"mono\": -1.0, \"usd\": 0.125}\r\n",
            "{\"usd\": 0.25, \"mono\": 9999, \"at\": 1}\r\n",
        ),
    )
    .unwrap();
    assert_eq!(file.open().snapshot(clock(0.0)), (0.375, 0.25));
    assert_eq!(file.open().snapshot(clock(1.0)), (0.25, 0.25));
}

#[test]
fn unwritable_parent_keeps_unpersisted_charges_in_memory() {
    let blocker = Fixture::new();
    fs::write(&blocker.0, b"blocker").unwrap();
    let mut book = Ledger::new(Some(blocker.0.join("unreachable.jsonl")));
    book.add(clock(0.0), 4.0);
    book.add(clock(1.0), 2.0);
    assert_eq!(book.snapshot(clock(1.0)), (6.0, 2.0));
    assert!(!book.reserve(clock(1.0), 0.125, 10.0));
    assert_eq!(fs::read(&blocker.0).unwrap(), b"blocker");
}

#[test]
fn an_unwritten_charge_cannot_hide_a_larger_written_one() {
    let file = Fixture::new();
    fs::create_dir(&file.0).unwrap();
    let mut book = file.open();
    book.add(clock(0.0), 0.125);
    fs::remove_dir(&file.0).unwrap();
    file.open().add(clock(1.0), 0.5);
    assert_eq!(book.snapshot(clock(2.0)), (0.625, 0.5));
    assert!(!book.reserve(clock(2.0), 0.5, 1.0));
}

#[test]
fn invalid_costs_or_caps_cannot_authorize_a_reservation() {
    for bad in [-0.25, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut book = Ledger::new(None);
        assert!(!book.reserve(clock(0.0), bad, 1.0));
        assert!(!book.reserve(clock(0.0), 0.125, bad));
    }
}

#[test]
fn invalid_charges_count_as_exhausted_budget() {
    for bad in [-0.25, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut book = Ledger::new(None);
        book.add(clock(0.0), bad);
        assert!(book.snapshot(clock(0.0)).0 >= BROKEN_USD);
        assert!(!book.reserve(clock(0.0), 0.125, 1.0));
        let file = Fixture::new();
        file.open().add(clock(0.0), bad);
        assert!(file.open().snapshot(clock(0.0)).0 >= BROKEN_USD);
        assert!(!file.open().reserve(clock(0.0), 0.125, 1.0));
    }
}

#[test]
fn a_broken_record_never_grants_credit() {
    let file = Fixture::new();
    for row in [
        "broken",
        "[0,0,0]",
        r#"{"at":1,"usd":0.25}"#,
        r#"{"at":100000,"mono":10000,"usd":-1.0}"#,
        r#"{"at":100000,"mono":10000,"usd":1e999}"#,
        r#"{"at":NaN,"mono":10000,"usd":0.125}"#,
        r#"{"at":100000,"mono":Infinity,"usd":0.125}"#,
    ] {
        fs::write(&file.0, format!("{row}\n")).unwrap();
        assert!(!file.open().reserve(clock(0.0), 0.125, 1.0));
        assert!(file.open().snapshot(clock(0.0)).0 >= BROKEN_USD);
    }
}

#[test]
fn independent_handles_cannot_both_reserve_the_remaining_budget() {
    let file = Fixture::new();
    let start = Barrier::new(2);
    let reserve = || {
        let mut book = file.open();
        start.wait();
        book.reserve(clock(0.0), 0.25, 0.25)
    };
    thread::scope(|scope| {
        let other = scope.spawn(reserve);
        let mine = reserve();
        assert_ne!(mine, other.join().unwrap());
    });
    assert_eq!(file.open().snapshot(clock(0.0)), (0.25, 0.25));
}

#[test]
fn compaction_preserves_recent_spend_and_both_concurrent_appends() {
    let file = Fixture::new();
    let mut seed = "{\"at\":1,\"mono\":-1e9,\"usd\":0.001}\n".repeat(205);
    seed.push_str("{\"at\":100000,\"mono\":10000,\"usd\":0.125}\n");
    fs::write(&file.0, seed).unwrap();
    let start = Barrier::new(2);
    let append = |cost| {
        let mut book = file.open();
        start.wait();
        book.add(clock(1.0), cost);
    };
    thread::scope(|scope| {
        scope.spawn(|| append(0.25));
        append(0.5);
    });
    let (total, last) = file.open().snapshot(clock(1.0));
    assert_eq!(total, 0.875);
    assert!(last == 0.25 || last == 0.5);
    assert_eq!(fs::read_to_string(&file.0).unwrap().lines().count(), 3);
}
