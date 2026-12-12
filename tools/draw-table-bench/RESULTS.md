# Native Windows measurements — December 12, 2026

Measured these CPU helper changes against the original bookkeeping from
`054e86347aa50684d03e90627fd8502eb7da1d47` on a Ryzen 7 5800X running
Windows 11 Pro, build 26300. Rust 1.98.1, release optimization and
`-C target-cpu=x86-64-v3` were used for every variant. The game was closed.
The runner read the existing High performance power plan without changing it.
Only benchmark processes were pinned to logical CPU 2, at normal priority.

The before and after variants run in the same executable. Two independent
timing passes contain 15 measured rounds each, with two additional warm-up
rounds discarded per pass. Each case/mode batch lasts at least 30 ms; ordering
rotates between rounds. The table reports the median of 30 batches per mode.
Allocation counts come from a separate instrumented executable after warm-up,
not from the timing executable. All native executable hashes matched the
recorded cross-compile artifacts.

## Combined change

Times are nanoseconds per synthetic table preparation, or per fresh-map build
for `new-map-*`. Percentages use the paired per-round reductions; rounded
medians alone can give a slightly different ratio.

| Case | Before ns | Combined ns | Paired time reduction | Allocation/reallocation calls before → after |
| --- | ---: | ---: | ---: | ---: |
| Small mixed, 16 entries | 119.7 | 25.5 | 78.6% | 3 → 0 |
| Medium mixed, 128 entries | 616.5 | 92.7 | 85.0% | 6 → 0 |
| Sparse, 256 entries | 1613.2 | 241.9 | 85.0% | 8 → 0 |
| Every slot, 1024 entries | 4098.7 | 418.4 | 89.8% | 11 → 0 |
| Byte views only | 287.6 | 127.8 | 55.6% | 5 → 0 |
| Duplicate half-view requests | 541.3 | 208.8 | 61.4% | 6 → 0 |
| Overlapping layout classes | 679.7 | 347.5 | 48.8% | 8 → 0 |
| Empty | 10.3 | 11.3 | −10.7% | 0 → 0 |
| Small, no overrides | 10.1 | 11.3 | −11.3% | 0 → 0 |
| New map, 16 entries | 11.0 | 11.0 | 0.9% | Not instrumented |
| New map, 128 entries | 77.3 | 79.8 | −3.1% | Not instrumented |
| New map, 1024 entries | 609.2 | 592.9 | 2.8% | Not instrumented |

The populated preparation cases improve consistently across both timing passes.
Empty/no-override cases regress by approximately 1 ns. Fresh 128-entry map
construction regresses by approximately 2.5 ns. The 16-entry and 1024-entry
fresh-map paired bootstrap intervals include zero, so these runs do not
establish a construction-time improvement for those sizes.

Zero allocation counts apply to these three warmed scratch vectors, not to
the entire renderer. Their first use and capacity growth still allocate;
command-list recycling releases oversized retained capacities.

## Contribution of each change

| Case | Before ns | Direct only ns | Scratch only ns | Combined ns |
| --- | ---: | ---: | ---: | ---: |
| Small mixed | 119.7 | 126.6 | 33.1 | 25.5 |
| Medium mixed | 616.5 | 363.6 | 328.0 | 92.7 |
| Sparse | 1613.2 | 670.6 | 1114.1 | 241.9 |
| Every slot | 4098.7 | 1033.3 | 3466.8 | 418.4 |
| Byte views only | 287.6 | 324.0 | 128.0 | 127.8 |
| Overlapping layout | 679.7 | 702.9 | 328.4 | 347.5 |

The direct-only helper path is not uniformly faster, especially with small
tables or no kind lookups. That mode also includes helper extraction, so the
columns are not an exact additive decomposition. Overlapping layouts retain
the original first-entry linear search and benefit primarily from buffer reuse.

## Verification and limits

- Native standalone harness: 6 passed.
- Native GPU tests: draw 37 passed / 4 ignored; descriptors 37 passed / 3 ignored;
  table fills 4 passed; pipeline blobs 17 passed / 2 ignored.
- The native per-adapter/driver/PIX PSO-scoping invariant passed.
- Normal and diagnostics-enabled Windows GPU crate builds passed.
- Portable generated/permuted-layout tests compare production helper outputs
  with the original algorithm. Overlapping slots preserve the original
  distinction between first-entry kind lookup and last-entry byte-view lookup.
- The synthetic view and kind sizes (128 / 2 bytes; optional kind 2 bytes)
  match the sizes reported by the real Windows GPU test binary.

These are single-threaded, repeatedly reused synthetic inputs with mostly
warm data. They do not establish the frequency of each case in the game.
They exclude the surrounding `stage_lists` work, outer scratch ownership
transfers, descriptor registry/format lookup, D3D12 calls, resource barriers,
GPU execution and cross-thread contention. No gameplay FPS or visual
improvement has been measured. Native gameplay/visual validation remains
separate work before promoting the change.

Raw data: `results/windows-5800x/`.
`analyze.py <results-folder>` reproduces the medians, per-pass measurements,
allocation counts and paired bootstrap intervals in `analysis.json`.
The script uses a fixed resampling seed. Those intervals describe the recorded
batches and do not include every source of system or workload uncertainty.
