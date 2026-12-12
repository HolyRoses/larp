# Native Windows comparison with PR 2606 — December 12, 2026

Common main base: `054e86347aa50684d03e90627fd8502eb7da1d47`.
Reference PR 2606 head: `0220a5a4b0ae350231d239735dc80fecce6ef05a`.
Machine: Ryzen 7 5800X, Windows 11 Pro build 26300, Rust 1.98.1,
release MSVC x64 with `-C target-cpu=x86-64-v3`. Game closed; benchmark
processes at normal priority on logical CPU 2. The High performance power
plan was read without changing it.

The reference preserves fresh twins, reused viewed/kinds with empty guards,
linear kind lookup and the two made-buffer hand-backs. The actual source port
in `pr2606-on-base.patch` builds on the pinned base and passed its native
correctness tests. Timings compare the CPU bookkeeping adapters in one
executable, **not full State::bind, complete PR runtime performance or gameplay**.

Two independent passes each discard two warm-up rounds and measure 15 rounds
of alternating/rotating modes, at least 30 ms per batch: 30 batches per case
and mode. Allocation counts use a separate instrumented binary, three rounds.
All data, per-pass medians and fixed-seed paired bootstrap intervals are in
`results/windows-5800x/`. Negative reductions mean a regression.

## Same-base timings

Times are nanoseconds per synthetic preparation. Fresh-map rows isolate index
construction; failure rows isolate a failed preparation/retry cycle. Percentages
are medians of paired per-round reductions and can differ from a ratio of
rounded pooled medians.

| Case | Main ns | PR 2606 ns | Candidate ns | Candidate time reduction vs PR 2606 |
| --- | ---: | ---: | ---: | ---: |
| small-mixed | 180.50 | 62.99 | 31.97 | 49.17% |
| medium-mixed | 780.26 | 501.91 | 109.52 | 78.09% |
| large-sparse | 1980.83 | 1450.68 | 283.26 | 80.33% |
| large-every-slot | 5595.58 | 3759.33 | 471.59 | 87.44% |
| byte-views-only | 379.26 | 113.66 | 151.17 | -32.88% |
| duplicate-halves | 638.19 | 461.39 | 216.10 | 53.20% |
| overlapping-layout | 905.55 | 506.78 | 544.89 | -7.61% |
| empty | 11.16 | 9.46 | 15.42 | -63.16% |
| small-no-overrides | 11.15 | 9.47 | 15.45 | -63.56% |
| new-map-16 | 11.08 | 10.93 | 10.81 | 1.52% |
| new-map-128 | 77.41 | 77.42 | 79.99 | -3.33% |
| new-map-1024 | 604.79 | 601.48 | 588.12 | 2.29% |
| failed-table-bind | 92.48 | 4.10 | 4.10 | 0.03% |
| failed-memory-bind | 37.80 | 8.24 | 8.23 | -0.06% |

The candidate is 49–87% faster than the reference in these half-view preparation
cases, while it is approximately 33% slower in byte-view-only, 8% slower in
overlapping-layout and 63% slower in empty/no-override cases. The empty-case
penalty is about 6 ns; byte-only and overlapping penalties are about 38 ns.
Fresh 128-entry map construction is about 2.6 ns slower (3.3%). Fresh 16/1024
map intervals include zero, so these runs establish no gain there.

The repaired failure paths are indistinguishable within the measured noise:
roughly 4.1 ns for the table case and 8.2 ns for the memory case, with both
versions keeping the allocation after warm-up.

## Allocation/reallocation calls per warmed preparation

| Case | Main | PR 2606 | Candidate |
| --- | ---: | ---: | ---: |
| small-mixed | 3 | 1 | 0 |
| medium-mixed | 6 | 3 | 0 |
| large-sparse | 8 | 4 | 0 |
| large-every-slot | 11 | 4 | 0 |
| byte-views-only | 5 | 0 | 0 |
| duplicate-halves | 6 | 3 | 0 |
| overlapping-layout | 8 | 3 | 0 |
| empty | 0 | 0 | 0 |
| small-no-overrides | 0 | 0 | 0 |
| failed-table-bind | 1 | 0 | 0 |
| failed-memory-bind | 1 | 0 | 0 |

Zero counts concern only the measured buffers after warm-up, not all renderer
allocations. Initial use/capacity growth still allocate; command-list recycling
continues to release oversized retained capacities.

## Variation between passes

The allocation-heavy **main** baselines varied substantially. This was not
observed to the same degree in the reference/candidate comparison. Examples:

| Case | Main A / B ns | PR 2606 A / B ns | Candidate A / B ns |
| --- | ---: | ---: | ---: |
| small-mixed | 238.37 / 126.00 | 63.51 / 62.54 | 31.99 / 31.79 |
| medium-mixed | 899.39 / 658.40 | 503.77 / 499.01 | 109.99 / 108.90 |
| byte-views-only | 459.05 / 300.44 | 113.86 / 113.61 | 151.11 / 151.27 |
| failed-table-bind | 155.76 / 31.83 | 4.11 / 4.08 | 4.11 / 4.09 |

The cause of main-baseline variation was not isolated. Do not treat pooled
main-relative percentages as precise gains; use the per-pass results and
allocation counts too. Bootstrap intervals describe the sampled batches, not
all allocator/system effects. These inputs are mostly warm, single-threaded,
and their gameplay frequency is unknown. Surrounding staging work, ownership
transfers, descriptor discovery, D3D12 calls, GPU execution and contention are
excluded. **No gameplay FPS or frame-time improvement is established.**

## Correctness and build checks

- Portable harness: 9 passed, with and without allocation instrumentation.
- Candidate native Windows: 9 harness tests plus GPU draw 39, descriptor 37,
  tablefill 4 and pipeline blobs 17 passed; 9 existing GPU tests ignored.
- Same-base actual PR 2606 port: GPU draw 32, descriptor 37, tablefill 4 and
  pipeline blobs 17 passed; 9 existing GPU tests ignored.
- Candidate Windows normal and diagnostics GPU builds passed; reference Windows
  GPU build passed. The PSO per-adapter/driver/PIX invariant passed natively.
- Both new failure regressions fail in an isolated mutation that discards made
  instead of returning it, and pass with restoration. Tests assert rejection,
  pointer/capacity preservation, retained contents and clean reuse on retry.
- All compared implementations match original table outputs over the fixed and
  255 generated/permuted fixtures, including sparse and overlapping slots.
- Native view/kind sizes match synthetic 128/2/2-byte shapes. CSV completeness
  (900 rows per timing pass, 180 allocation rows) and binary hashes verified.

Correctness tests use no timing assertions. Native gameplay/visual equivalence
and D3D12 Debug Layer validation remain separate work.
