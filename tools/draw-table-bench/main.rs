//! Synthetic descriptor bookkeeping benchmark; no game data or GPU required.
mod pr2606;
mod previous_work;
#[path = "../../crates/larp-gpu/src/draw/table_work.rs"]
mod table_work;

use std::{
    hint::black_box,
    time::{Duration, Instant},
};
use table_work::Scratch;

// A 128-byte owned stand-in for descriptor::View. No driver, allocation,
// descriptor lookup or format-conversion cost is simulated by find().
type View = [u64; 16];
// Match the production ResourceType variant shape without importing the
// shader compiler into this dependency-free harness.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Srv,
    Sampler,
    Cbv,
    Uav,
    Other(u8),
}
type Work = Scratch<View, Kind>;
type PreviousWork = previous_work::Scratch<View, Kind>;
const INDEX: u32 = 0xffff;

#[cfg(feature = "count-allocations")]
mod allocations {
    use std::{
        alloc::{GlobalAlloc, Layout, System},
        sync::atomic::{AtomicU64, Ordering},
    };
    pub static COUNT: AtomicU64 = AtomicU64::new(0);
    pub static BYTES: AtomicU64 = AtomicU64::new(0);
    pub struct Allocator;
    unsafe impl GlobalAlloc for Allocator {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            COUNT.fetch_add(1, Ordering::Relaxed);
            BYTES.fetch_add(layout.size() as u64, Ordering::Relaxed);
            unsafe { System.alloc(layout) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            unsafe { System.dealloc(ptr, layout) }
        }
        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
            COUNT.fetch_add(1, Ordering::Relaxed);
            BYTES.fetch_add(size as u64, Ordering::Relaxed);
            unsafe { System.realloc(ptr, layout, size) }
        }
    }
}
#[cfg(feature = "count-allocations")]
#[global_allocator]
static ALLOCATOR: allocations::Allocator = allocations::Allocator;

struct Fixture {
    name: &'static str,
    entries: Vec<u32>,
    unique_slots: bool,
    at: Vec<u16>,
    bytes: Vec<u16>,
    halves: Vec<u32>,
    slot_bits: Vec<u64>,
    every_slot: bool,
}

impl Fixture {
    fn new(
        name: &'static str,
        count: usize,
        halves: usize,
        bytes: usize,
        sparse: bool,
        every_slot: bool,
    ) -> Self {
        let entries: Vec<_> = (0..count)
            .map(|i| {
                let slot = if sparse { i * 3 + 1 } else { i } as u32;
                slot | ((i as u32 % 3) << 16) | ((i as u32 & 15) << 27)
            })
            .collect();
        let slots = entries.last().map_or(0, |e| (e & INDEX) as usize + 1);
        let mut at = vec![0; slots];
        let mut overlaps = 0;
        for (i, &entry) in entries.iter().enumerate() {
            table_work::index_entry(&mut at, &mut overlaps, entry & INDEX, i as u16 + 1);
        }
        let pick = |i: usize| entries[(i * 37 + count / 2) % count] & INDEX;
        let halves = (0..halves)
            .map(|i| {
                // Include duplicates and slots absent from the layout, but still
                // inside a hypothetical view heap, as production permits.
                let slot = if sparse && i % 5 == 4 {
                    slots as u32 + 3
                } else {
                    pick(i)
                };
                slot * 8 + (i as u32 % 2)
            })
            .collect();
        let bytes = (0..bytes).map(|i| pick(i) as u16).collect();
        Self {
            name,
            unique_slots: overlaps == 0,
            entries,
            at,
            bytes,
            halves,
            slot_bits: vec![0xaaaa_aaaa_aaaa_aaaa; slots.div_ceil(64)],
            every_slot,
        }
    }
    fn find(&self, slot: u32) -> Option<(View, View)> {
        // Deterministic format misses, plus varying view data to retain copies.
        (slot % 7 != 3).then(|| ([u64::from(slot); 16], [u64::from(slot) ^ 0x1234; 16]))
    }
    fn reads(&self, slot: u32) -> bool {
        slot % 4 != 1
    }
}

fn kind(entry: u32) -> Kind {
    match entry >> 16 & 3 {
        0 => Kind::Srv,
        1 => Kind::Uav,
        _ => Kind::Cbv,
    }
}

/// Original stage_lists/half_twins bookkeeping at 054e8634, using fresh
/// vectors and linear kind lookup. Only the D3D-backed view discovery is
/// substituted by Fixture::find; all compared paths use that same callback.
fn original(f: &Fixture) -> Work {
    let mut twins = Vec::new();
    for &dword in &f.halves {
        let k = dword / 8;
        if let Some((view, twin)) = f.find(k)
            && !twins.iter().any(|w: &(u32, View, View)| w.0 == k)
        {
            twins.push((k, view, twin));
        }
    }
    let viewed = f
        .bytes
        .iter()
        .filter(|&&k| {
            let slot = f
                .slot_bits
                .get(k as usize / 64)
                .is_some_and(|w| w & 1 << (k % 64) != 0);
            (f.every_slot || slot) && f.reads(u32::from(k))
        })
        .filter_map(|&k| {
            Some((
                u32::from(k),
                kind(
                    *f.entries
                        .get(usize::from(*f.at.get(k as usize)?).checked_sub(1)?)?,
                ),
            ))
        })
        .collect();
    let kinds = twins
        .iter()
        .map(|(k, ..)| {
            f.entries
                .iter()
                .find(|&&e| e & INDEX == *k)
                .map(|&e| kind(e))
        })
        .collect();
    Scratch {
        twins,
        viewed,
        kinds,
    }
}

fn prepare<const DIRECT: bool>(f: &Fixture, work: &mut Work) {
    table_work::collect_twins(&f.halves, &mut work.twins, |slot| f.find(slot));
    table_work::collect_viewed(
        &f.entries,
        &f.at,
        &f.bytes,
        &f.slot_bits,
        f.every_slot,
        |k| f.reads(k),
        kind,
        &mut work.viewed,
    );
    if DIRECT {
        table_work::collect_kinds(
            &f.entries,
            &f.at,
            f.unique_slots,
            &work.twins,
            kind,
            &mut work.kinds,
        );
    } else {
        work.kinds.clear();
        work.kinds.extend(work.twins.iter().map(|(k, ..)| {
            f.entries
                .iter()
                .find(|&&e| e & INDEX == *k)
                .map(|&e| kind(e))
        }));
    }
}

fn prepare_previous(f: &Fixture, work: &mut PreviousWork) {
    previous_work::collect_twins(&f.halves, &mut work.twins, |slot| f.find(slot));
    previous_work::collect_viewed(
        &f.entries,
        &f.at,
        &f.bytes,
        &f.slot_bits,
        f.every_slot,
        |k| f.reads(k),
        kind,
        &mut work.viewed,
    );
    previous_work::collect_kinds(
        &f.entries,
        &f.at,
        f.unique_slots,
        &work.twins,
        kind,
        &mut work.kinds,
    );
}

fn observe_parts(
    twins: &[(u32, View, View)],
    viewed: &[(u32, Kind)],
    kinds: &[Option<Kind>],
) -> usize {
    black_box((twins, viewed, kinds));
    twins.len() ^ (viewed.len() << 8) ^ (kinds.len() << 16)
}

fn observe(work: &Work) -> usize {
    observe_parts(&work.twins, &work.viewed, &work.kinds)
}

fn run(mode: usize, f: &Fixture, work: &mut Work, previous: &mut PreviousWork) -> usize {
    match mode {
        0 => observe(&original(black_box(f))),
        1 => {
            let mut fresh = Work::default();
            prepare::<true>(black_box(f), &mut fresh);
            observe(&fresh)
        }
        2 => {
            prepare::<false>(black_box(f), work);
            let n = observe(work);
            work.finish();
            n
        }
        3 => {
            prepare::<true>(black_box(f), work);
            let n = observe(work);
            work.finish();
            n
        }
        4 => {
            let twins = pr2606::prepare(black_box(f), work);
            observe_parts(&twins, &work.viewed, &work.kinds)
        }
        5 => {
            prepare_previous(black_box(f), previous);
            let n = observe_parts(&previous.twins, &previous.viewed, &previous.kinds);
            previous.clear();
            n
        }
        _ => unreachable!(),
    }
}

fn fixtures() -> Vec<Fixture> {
    let mut overlap = Fixture::new("overlapping-layout", 128, 16, 24, false, true);
    overlap.entries.extend((0..32).map(|k| k | 2 << 16));
    overlap.at.fill(0);
    let mut overlaps = 0;
    for (i, &entry) in overlap.entries.iter().enumerate() {
        table_work::index_entry(&mut overlap.at, &mut overlaps, entry & INDEX, i as u16 + 1);
    }
    overlap.unique_slots = overlaps == 0;
    assert!(!overlap.unique_slots);
    vec![
        Fixture::new("empty", 0, 0, 0, false, false),
        Fixture::new("small-no-overrides", 16, 0, 0, false, false),
        Fixture::new("small-mixed", 16, 4, 4, false, false),
        Fixture::new("medium-mixed", 128, 16, 24, false, false),
        Fixture::new("large-sparse", 256, 32, 64, true, false),
        Fixture::new("large-every-slot", 1024, 32, 128, false, true),
        Fixture::new("byte-views-only", 256, 0, 64, false, true),
        Fixture::new("duplicate-halves", 16, 64, 8, false, true),
        overlap,
    ]
}

fn verify(f: &Fixture) {
    let expected = original(f);
    let mut work = Work::default();
    for _ in 0..3 {
        for direct in [false, true] {
            if direct {
                prepare::<true>(f, &mut work);
            } else {
                prepare::<false>(f, &mut work);
            }
            assert_eq!(expected.twins, work.twins, "{} twins", f.name);
            assert_eq!(expected.viewed, work.viewed, "{} viewed", f.name);
            assert_eq!(expected.kinds, work.kinds, "{} kinds", f.name);
        }
        let twins = pr2606::prepare(f, &mut work);
        assert_eq!(expected.twins, twins, "{} PR2606 twins", f.name);
        assert_eq!(expected.viewed, work.viewed, "{} PR2606 viewed", f.name);
        assert_eq!(expected.kinds, work.kinds, "{} PR2606 kinds", f.name);
        let mut previous = PreviousWork::default();
        prepare_previous(f, &mut previous);
        assert_eq!(expected.twins, previous.twins, "{} previous twins", f.name);
        assert_eq!(
            expected.viewed, previous.viewed,
            "{} previous viewed",
            f.name
        );
        assert_eq!(expected.kinds, previous.kinds, "{} previous kinds", f.name);
    }
}

fn main() {
    let fixtures = fixtures();
    for f in &fixtures {
        verify(f);
    }
    let args: Vec<_> = std::env::args().collect();
    let rounds: usize = args.get(1).map(|s| s.parse().unwrap()).unwrap_or(15);
    let names = [
        "before",
        "direct-only",
        "scratch-only",
        "combined",
        "pr2606",
        "previous",
    ];
    eprintln!(
        "verified {} fixtures; {} measured rounds; synthetic View={} bytes; Kind={} bytes; Option<Kind>={} bytes; allocation counting={}",
        fixtures.len(),
        rounds,
        size_of::<View>(),
        size_of::<Kind>(),
        size_of::<Option<Kind>>(),
        cfg!(feature = "count-allocations")
    );
    eprintln!("PR2606 reference head: {}", pr2606::HEAD);
    println!(
        "round,case,mode,iterations,elapsed_ns,ns_per_bind,allocations,allocated_bytes,checksum"
    );
    if args.get(2).is_some_and(|scope| scope == "index") {
        index_bench(rounds);
        return;
    }
    for round in 0..rounds + 2 {
        for j in 0..fixtures.len() {
            let f = &fixtures[(j + round) % fixtures.len()];
            for k in 0..names.len() {
                let mode = (k + round) % names.len();
                let mut work = Work::default();
                let mut previous = PreviousWork::default();
                for _ in 0..16 {
                    black_box(run(mode, f, &mut work, &mut previous));
                }
                #[cfg(feature = "count-allocations")]
                let before = (
                    allocations::COUNT.load(std::sync::atomic::Ordering::Relaxed),
                    allocations::BYTES.load(std::sync::atomic::Ordering::Relaxed),
                );
                let start = Instant::now();
                let (mut n, mut checksum) = (0u64, 0usize);
                loop {
                    for _ in 0..128 {
                        checksum = checksum.wrapping_add(run(mode, f, &mut work, &mut previous));
                    }
                    n += 128;
                    if start.elapsed() >= Duration::from_millis(30) {
                        break;
                    }
                }
                let elapsed = start.elapsed().as_nanos();
                #[cfg(feature = "count-allocations")]
                let counts = (
                    allocations::COUNT.load(std::sync::atomic::Ordering::Relaxed) - before.0,
                    allocations::BYTES.load(std::sync::atomic::Ordering::Relaxed) - before.1,
                );
                #[cfg(not(feature = "count-allocations"))]
                let counts = ("NA", "NA");
                if round >= 2 {
                    println!(
                        "{},{},{},{},{},{:.4},{},{},{}",
                        round - 2,
                        f.name,
                        names[mode],
                        n,
                        elapsed,
                        elapsed as f64 / n as f64,
                        counts.0,
                        counts.1,
                        checksum
                    );
                }
            }
        }
    }
    index_bench(rounds);
    failure_bench(rounds);
}

/// Isolate the extra unique-slot bookkeeping during a fresh list build.
/// Existing vector capacity is reused, as Built::stand does on rebuild.
fn index_bench(rounds: usize) {
    for count in [16, 128, 1024] {
        let mut at = vec![0u16; count];
        let slots: Vec<u32> = (0..count as u32).collect();
        for round in 0..rounds + 2 {
            for offset in 0..4 {
                let mode = (round + offset) % 4;
                let start = Instant::now();
                let mut n = 0u64;
                loop {
                    for _ in 0..128 {
                        at.fill(0);
                        let mut unique = true;
                        let mut overlaps = 0;
                        for (i, &slot) in black_box(&slots).iter().enumerate() {
                            match mode {
                                1 => table_work::index_entry(
                                    &mut at,
                                    &mut overlaps,
                                    slot,
                                    i as u16 + 1,
                                ),
                                3 => previous_work::index_entry(
                                    &mut at,
                                    &mut unique,
                                    slot,
                                    i as u16 + 1,
                                ),
                                _ => at[slot as usize] = i as u16 + 1,
                            }
                        }
                        if mode == 1 {
                            unique = overlaps == 0;
                        }
                        black_box((&at, unique));
                    }
                    n += 128;
                    if start.elapsed() >= Duration::from_millis(30) {
                        break;
                    }
                }
                let elapsed = start.elapsed().as_nanos();
                if round >= 2 {
                    println!(
                        "{},new-map-{},{},{},{},{:.4},NA,NA,0",
                        round - 2,
                        count,
                        ["before", "combined", "pr2606", "previous"][mode],
                        n,
                        elapsed,
                        elapsed as f64 / n as f64
                    );
                }
            }
        }
    }
}

/// A failure plus the next preparation, excluding any GPU/memory discovery.
/// Baseline loses made; both repaired paths keep exactly that allocation.
fn failure_cycle(mode: usize, table_failure: bool, scratch: &mut Vec<(u8, u32)>) -> bool {
    let mut made = std::mem::take(scratch);
    made.clear();
    if table_failure {
        made.push((0, u32::MAX));
    } else {
        made.extend((0..16).map(|k| (k, u32::from(k) * 128)));
    }
    black_box(&made);
    match mode {
        0 => {
            drop(made);
            false
        }
        1 => pr2606::failed_bind(scratch, made),
        2 => table_work::failed_bind(scratch, made),
        3 => previous_work::failed_bind(scratch, made),
        _ => unreachable!(),
    }
}

fn failure_bench(rounds: usize) {
    for (name, table_failure) in [("failed-table-bind", true), ("failed-memory-bind", false)] {
        for round in 0..rounds + 2 {
            for offset in 0..4 {
                let mode = (round + offset) % 4;
                let mut scratch = Vec::new();
                for _ in 0..16 {
                    black_box(failure_cycle(mode, table_failure, &mut scratch));
                }
                #[cfg(feature = "count-allocations")]
                let before = (
                    allocations::COUNT.load(std::sync::atomic::Ordering::Relaxed),
                    allocations::BYTES.load(std::sync::atomic::Ordering::Relaxed),
                );
                let start = Instant::now();
                let mut n = 0u64;
                loop {
                    for _ in 0..128 {
                        black_box(failure_cycle(mode, table_failure, &mut scratch));
                    }
                    n += 128;
                    if start.elapsed() >= Duration::from_millis(30) {
                        break;
                    }
                }
                let elapsed = start.elapsed().as_nanos();
                #[cfg(feature = "count-allocations")]
                let counts = (
                    allocations::COUNT.load(std::sync::atomic::Ordering::Relaxed) - before.0,
                    allocations::BYTES.load(std::sync::atomic::Ordering::Relaxed) - before.1,
                );
                #[cfg(not(feature = "count-allocations"))]
                let counts = ("NA", "NA");
                if round >= 2 {
                    println!(
                        "{},{},{},{},{},{:.4},{},{},0",
                        round - 2,
                        name,
                        ["before", "pr2606", "combined", "previous"][mode],
                        n,
                        elapsed,
                        elapsed as f64 / n as f64,
                        counts.0,
                        counts.1
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn production_helpers_match_original_for_fixtures_and_layout_changes() {
        let mut work = Work::default();
        for f in fixtures().iter().cycle().take(48) {
            verify(f);
            let expected = original(f);
            prepare::<true>(f, &mut work);
            assert_eq!(expected.twins, work.twins);
            assert_eq!(expected.viewed, work.viewed);
            assert_eq!(expected.kinds, work.kinds);
            work.finish();
        }
    }
    #[test]
    fn failed_bind_comparator_matches_rejection_and_retention() {
        for table_failure in [false, true] {
            let mut reference = Vec::with_capacity(64);
            let mut candidate = Vec::with_capacity(64);
            let reference_pointer = reference.as_ptr();
            let candidate_pointer = candidate.as_ptr();
            for _ in 0..3 {
                assert!(!failure_cycle(1, table_failure, &mut reference));
                assert!(!failure_cycle(2, table_failure, &mut candidate));
                assert_eq!(reference, candidate);
                assert_eq!(reference.as_ptr(), reference_pointer);
                assert_eq!(candidate.as_ptr(), candidate_pointer);
            }
        }
    }

    #[test]
    fn generated_sparse_layouts_match_original() {
        let mut seed = 0x12345678u64;
        for count in 1..256 {
            let mut f = Fixture::new(
                "generated",
                count,
                count % 37,
                count % 61,
                true,
                count % 2 == 0,
            );
            // Change entry order, flags, and the slot-to-entry map together.
            for i in (1..count).rev() {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                f.entries.swap(i, seed as usize % (i + 1));
            }
            for (i, &entry) in f.entries.iter().enumerate() {
                f.at[(entry & INDEX) as usize] = i as u16 + 1;
            }
            verify(&f);
        }
    }
}
