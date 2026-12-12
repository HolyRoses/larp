# Native Windows descriptor preparation comparison — December 12, 2026

Common main base: `054e86347aa50684d03e90627fd8502eb7da1d47`.
Reference PR 2606 head: `0220a5a4b0ae350231d239735dc80fecce6ef05a`.
Previous candidate: `a4f4573e51cd93387a12050143da53f07939bb36`.
Machine: Ryzen 7 5800X, Windows 11 Pro build 26300, Rust 1.98.1,
release MSVC x64 with `-C target-cpu=x86-64-v3`. Game closed; benchmark
processes at normal priority on logical CPU 2. The existing High performance
power plan was read without changing it.

The reference preserves fresh twins, reused viewed/kinds with empty guards,
linear kind lookup and both made-buffer hand-backs. The actual source port in
`pr2606-on-base.patch` builds on the pinned base and passed native correctness
tests. `previous_work.rs` freezes the previous candidate's runtime helpers;
its adapter also preserves the previous clear-all cleanup protocol.

Two independent timing passes each discard two warm-up rounds and measure 15
rounds with alternating/rotating modes, at least 30 ms per batch: 30 batches
per case/mode. Nine preparation fixtures compare main, PR 2606, the previous
candidate, the refined candidate and two ablations. Three fresh-index and two
failure/retry fixtures compare the four complete implementations. There are
74 batches per round, 1110 rows per timing CSV. Allocation counts use a separate
instrumented binary for three rounds (222 rows), so counters do not contaminate
the timing executable. Raw data, per-pass medians and fixed-seed paired bootstrap
intervals are in `results/windows-5800x/`.

## Same-base timings

Times are nanoseconds per synthetic preparation. Fresh-map rows isolate index
construction; failure rows isolate a failed preparation/retry cycle. Positive
time reduction means faster; negative means slower. Percentages are medians of
paired per-round reductions, not ratios of rounded pooled medians.

| Case | Main ns | PR 2606 ns | Previous ns | Refined ns | Reduction vs PR 2606 | Reduction vs previous |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| small-mixed | 125.027 | 63.225 | 32.476 | 28.020 | 56.06% | 13.64% |
| medium-mixed | 611.768 | 481.858 | 109.641 | 91.669 | 80.95% | 16.26% |
| large-sparse | 1541.069 | 1433.222 | 285.750 | 235.173 | 83.82% | 18.51% |
| large-every-slot | 4085.897 | 3733.079 | 472.709 | 400.671 | 89.27% | 15.07% |
| byte-views-only | 300.867 | 116.795 | 150.314 | 115.656 | 0.90% | 23.06% |
| duplicate-halves | 501.034 | 442.052 | 216.508 | 211.594 | 52.16% | 2.62% |
| overlapping-layout | 681.822 | 493.550 | 541.808 | 327.028 | 33.91% | 39.67% |
| empty | 11.124 | 9.504 | 15.182 | 9.707 | -2.13% | 36.04% |
| small-no-overrides | 11.127 | 9.501 | 15.175 | 9.702 | -2.09% | 36.04% |
| new-map-16 | 10.893 | 10.797 | 10.565 | 9.682 | 10.43% | 8.49% |
| new-map-128 | 76.373 | 76.406 | 77.478 | 68.109 | 10.94% | 12.18% |
| new-map-1024 | 580.771 | 580.866 | 586.168 | 503.227 | 13.40% | 14.37% |
| failed-table-bind | 30.745 | 1.656 | 1.656 | 1.656 | 0.01% | -0.02% |
| failed-memory-bind | 37.167 | 4.822 | 4.789 | 4.819 | 0.06% | -0.56% |

Every populated preparation fixture takes less time than the previous candidate
(2.6–39.7% reduction). Against PR 2606, byte-view-only is now 0.9% faster and overlapping layouts
are 33.9% faster. Both previously slower cases now show reductions in this
same-executable comparison. The other half-view cases retain 52–89% reductions against that
reference. Fresh-index construction is 10.4–13.4% faster than PR 2606.

Empty/no-override paths retain a small regression: approximately **0.2 ns (2.1%)**
versus PR 2606, down from roughly 6 ns. Their paired 95% intervals are about
−2.21% to −2.11% and −2.17% to −2.04%, respectively; this is not a zero-regression
claim. Failure paths are effectively tied with PR 2606 (intervals span zero).
The memory-failure case is about 0.03 ns slower than the previous candidate;
that shared cleanup helper is unchanged by this refinement.

The implementation uses explicit empty guards, selects direct/fallback kind
lookup once per table, and drops owned twin views on every exit. Copy-only
view/kind metadata is refreshed by its collector rather than redundantly cleared
at both stage boundaries. Fresh-index construction ORs previous one-based entry
markers into a local accumulator and converts it to the uniqueness flag once.
Overlapping layouts still use first-entry kind semantics and last-entry byte
view semantics.

## Allocation/reallocation calls per warmed preparation

| Case | Main | PR 2606 | Previous | Refined |
| --- | ---: | ---: | ---: | ---: |
| small-mixed | 3 | 1 | 0 | 0 |
| medium-mixed | 6 | 3 | 0 | 0 |
| large-sparse | 8 | 4 | 0 | 0 |
| large-every-slot | 11 | 4 | 0 | 0 |
| byte-views-only | 5 | 0 | 0 | 0 |
| duplicate-halves | 6 | 3 | 0 | 0 |
| overlapping-layout | 8 | 3 | 0 | 0 |
| empty | 0 | 0 | 0 | 0 |
| small-no-overrides | 0 | 0 | 0 | 0 |
| failed-table-bind | 1 | 0 | 0 | 0 |
| failed-memory-bind | 1 | 0 | 0 | 0 |

Zero counts concern only these measured buffers after warm-up, not all renderer
allocations. Initial use and capacity growth still allocate; existing
command-list recycling releases oversized retained capacities.

## Variation and limits

Representative per-pass medians from this capture:

| Case | Main A / B ns | PR 2606 A / B ns | Previous A / B ns | Refined A / B ns |
| --- | ---: | ---: | ---: | ---: |
| small-mixed | 127.191 / 121.278 | 64.218 / 62.028 | 32.586 / 31.815 | 30.284 / 27.154 |
| medium-mixed | 614.596 / 608.349 | 483.255 / 480.031 | 111.131 / 109.105 | 91.540 / 91.697 |
| byte-views-only | 299.511 / 301.890 | 116.880 / 116.692 | 150.238 / 150.368 | 115.633 / 115.673 |
| overlapping-layout | 680.602 / 683.728 | 498.056 / 490.504 | 541.987 / 541.495 | 327.344 / 326.250 |
| empty | 11.123 / 11.124 | 9.500 / 9.505 | 15.180 / 15.183 | 9.708 / 9.706 |

Use both passes and the paired intervals rather than treating pooled medians as
exact gains. The intervals describe recorded batches, not every source of
allocator, compiler or system uncertainty. Inputs are mostly warm,
single-threaded and synthetic; their frequency in gameplay is unknown.

These comparisons cover CPU bookkeeping adapters, **not full State::bind or
complete-PR runtime performance**. Discovery uses a synthetic callback with
128-byte views and 2-byte kind/optional-kind values, matching native type sizes.
Surrounding staging, outer scratch ownership transfers, descriptor discovery,
D3D12 calls, GPU execution and contention are excluded. **No gameplay FPS or
frame-time improvement is established.** Native visual/gameplay equivalence and
D3D12 Debug Layer validation remain separate work.

## Correctness and build checks

- Portable harness: 10 passed, with and without allocation instrumentation.
- Refined candidate native Windows: 10 harness tests passed; GPU draw 40,
  descriptor 37, tablefill 4 and pipeline blobs 17 passed (98 total); 9 existing
  GPU tests ignored.
- Same-base actual PR 2606 port: draw 32, descriptor 37, tablefill 4 and pipeline
  blobs 17 passed (90 total); 9 existing GPU tests ignored.
- Candidate normal and diagnostics Windows GPU builds passed; reference Windows
  GPU build passed. Native per-adapter/driver/PIX PSO invariant passed.
- Two failure regressions assert rejection, pointer/capacity preservation,
  retained contents and clean retry. Both fail in an isolated mutation that
  discards `made` instead of returning it.
- Cleanup tests verify that resource references are released on failure and
  repeated finish/reuse, capacity is retained, and collectors replace retained
  copy-only metadata. Overlap tests verify that later distinct entries cannot
  erase a previously detected overlap.
- All compared implementations match original table outputs over fixed fixtures
  and 255 generated/permuted layouts, including sparse and overlapping slots.
- Complete libtest summaries, source/binary hashes and CSV row counts verified.
  Analysis is reproducible byte-for-byte with fixed resampling seeds. Correctness
  tests contain no timing assertions. `git diff --check` passes.
