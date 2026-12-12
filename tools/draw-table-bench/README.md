# Descriptor table bookkeeping benchmark

This dependency-free harness feeds fixed owned data into the production helpers
in `crates/larp-gpu/src/draw/table_work.rs`. No game files or GPU are needed.
It compares twins, selected byte views, ordering and resource kinds against the
original bookkeeping from main `054e86347aa50684d03e90627fd8502eb7da1d47`
before timing. Generated tests also permute layouts and exercise overlapping
classes, failures and retries. Production collectors have explicit empty guards
and select unique/overlapping kind lookup once per table. `finish()` always drops
twins; copy-only viewed/kind metadata is refreshed by its collector when used.
The retained capacities still follow the command-list recycling bound.
Fresh index construction ORs previous nonzero entry markers into a local integer
and converts it to the uniqueness flag once, avoiding per-entry boolean work.

## Same-base reference

`pr2606.rs` freezes the CPU preparation behavior from PR 2606 head
`0220a5a4b0ae350231d239735dc80fecce6ef05a`: fresh twin storage,
reused viewed/kinds with their empty guards, linear first-entry kind lookup,
and returning `made` on both bind failures. `pr2606-on-base.patch` ports that
change onto the same main revision, preserving that base's packed-shift handling.
The actual port is separately compiled and correctness-tested on Windows.

The `before`, `pr2606`, `previous` and `combined` modes run in the same executable
with the same synthetic callback and inputs. `previous_work.rs` freezes the
runtime helpers from public commit `a4f4573e51cd93387a12050143da53f07939bb36`
and the adapter keeps its old clear-all cleanup protocol. This measures whether
the refinement preserves the previous candidate's gains, not just its relation
to main or PR 2606. `direct-only` and `scratch-only` are
additional ablations; **scratch-only is not the PR 2606 implementation**, since
it also reuses twins. Helper-based ablations include helper extraction, so their
costs are not an exact additive decomposition.

The measured preparation operations are half-view collection, byte-view
filtering and kind lookup. The discovery callback supplies synthetic 128-byte
values; kind/optional-kind sizes are both 2 bytes, matching native types.
The harness excludes D3D12 calls, descriptor registry/format discovery,
outer scratch ownership transfers, GPU execution and gameplay FPS. The reference
mode is a synthetic comparison of those CPU routines, not a full-game A/B.

## Measurements

Nine preparation fixtures cover empty/no-override paths, 16/128-entry mixed
tables, sparse tables, 1024 entries, byte views, duplicate half requests and
overlapping classes. Three `new-map-*` cases isolate fresh index construction.
Two `failed-*-bind` cases measure a failure/retry cycle: main discards `made`,
while PR 2606 and the candidate retain its allocation. Those cycles exclude
actual table/memory discovery failures and their GPU work.

Each batch runs at least 30 ms. Case/mode order rotates; two warm-up rounds are
discarded. The runner captures two 15-round timing passes and one separate
3-round allocation pass. Each timing CSV has 1110 measured rows; allocation CSV
has 222. Allocation counting uses a separate binary so its atomics do not
contaminate the timing executable. `NA` allocation fields are not instrumented.
Warm-up and capacity growth still allocate; zero counts concern warmed buffers.

See `RESULTS.md` and `results/windows-5800x/` for all measured cases, both passes,
allocation counts and uncertainty. These repeatedly reused inputs are mostly
warm and do not establish the mixture of cases in gameplay. Allocator-heavy main baselines can vary; report the per-pass spread
rather than generalizing pooled percentages to gameplay.

## Build and run

```sh
cargo test --manifest-path tools/draw-table-bench/Cargo.toml
```

On Windows, use identical compiler/CPU flags for both executables:

```powershell
$env:RUSTFLAGS='-C target-cpu=x86-64-v3'
cargo build --release --manifest-path tools/draw-table-bench/Cargo.toml
Copy-Item tools/draw-table-bench/target/release/draw-table-bench.exe ./draw-table-bench.exe
cargo build --release --features count-allocations --manifest-path tools/draw-table-bench/Cargo.toml
Copy-Item tools/draw-table-bench/target/release/draw-table-bench.exe ./draw-table-allocations.exe
```

On macOS use `cargo xwin build --target x86_64-pc-windows-msvc` with the same
manifest and flags. Build the portable test executable using
`cargo test --release --no-run`, then copy it as `draw-table-tests.exe`.
Place these binaries beside `run.ps1` in a separate benchmark folder. An optional
`larp-gpu-tests.exe` runs the focused production GPU tests before timing.
For the reference port, apply `pr2606-on-base.patch` with
`git apply --unidiff-zero` in a separate checkout of the pinned main revision,
then build its GPU tests normally.

Close the game and heavy applications, then run `run.ps1`. The runner checks
that larp is closed, records hardware/binary hashes and checks complete libtest
summaries and CSV row counts. Timing processes use logical CPU 2, normal priority;
this changes only the benchmark process. It does not change drivers, game
settings, saves, caches or system security settings.

```sh
python3 tools/draw-table-bench/analyze.py tools/draw-table-bench/results/windows-5800x
```

An optional second benchmark argument `index` runs only fresh-map cases, e.g.
`draw-table-bench.exe 15 index`.

The analysis pairs the same file/round across modes and reports medians,
per-pass medians, allocation counts and bootstrap intervals using fixed seeds.
Positive time reductions mean faster; negative reductions mean regression.
Intervals describe recorded batches and do not include every source of system
or workload uncertainty. Correctness tests contain no timing assertions.
