# Descriptor table bookkeeping benchmark

This harness injects deterministic owned data into the production helpers in
`crates/larp-gpu/src/draw/table_work.rs`. It needs no game files, GPU, network,
or external Rust dependencies. It verifies the resulting twins, selected
byte views, ordering and resource kinds against the original bookkeeping
from commit `054e86347aa50684d03e90627fd8502eb7da1d47` before timing anything.

The measured operations are half-view collection, byte-view filtering and
resource-kind lookup. The view-discovery callback returns synthetic 128-byte
values. It does **not** measure D3D12 calls, descriptor registry lookup,
format conversion, GPU execution, command submission or gameplay FPS.

The modes are `before` (fresh vectors and linear kind search), `direct-only`,
`scratch-only` and `combined`. The helper-based modes include the shared-helper
refactoring, so their differences are not an exact additive decomposition.
Layouts with overlapping slots retain first-entry linear kind lookup; byte-view
selection continues using the slot map's last-entry semantics.

Fixtures cover empty/no-override paths, 16-entry and 128-entry tables, sparse
tables, 1024 entries, byte views alone, duplicate half-view requests and
overlapping layout classes. Generated regression cases also permute entry order
and rebuild the slot map. `new-map-*` cases separately measure the extra
unique-slot tracking during fresh-list construction; the other cases model
repeated preparation using a list which is already built.

Each timed batch lasts at least 30 ms. Two warm-up rounds are discarded, and
case and mode order rotate between rounds. The runner takes two independent
15-round timing runs and a separate allocation-counting run. Allocation counting
uses a different executable so its atomic counters do not distort reported
timings. The uninstrumented executable's allocation columns are unused;
allocation results must come from `allocations.csv`.

Run portable regression tests from the repository root:

```sh
cargo test --manifest-path tools/draw-table-bench/Cargo.toml
```

Build on Windows, using the same compiler and CPU flags for both executables:

```powershell
$env:RUSTFLAGS='-C target-cpu=x86-64-v3'
cargo build --release --manifest-path tools/draw-table-bench/Cargo.toml
Copy-Item tools/draw-table-bench/target/release/draw-table-bench.exe ./draw-table-bench.exe
cargo build --release --features count-allocations --manifest-path tools/draw-table-bench/Cargo.toml
Copy-Item tools/draw-table-bench/target/release/draw-table-bench.exe ./draw-table-allocations.exe
```

Alternatively use `cargo xwin build --target x86_64-pc-windows-msvc` on macOS
with the same manifest and release flags. Build the portable test executable
with `cargo test --release --no-run` and copy it as `draw-table-tests.exe`.
Place the three executables beside `run.ps1` in a separate benchmark folder.

Close the game and other heavy applications, then run `run.ps1`. It checks that
larp is closed, records hardware and binary hashes, runs regression tests, and
writes timestamped CSV results. Timing processes use logical CPU 2, normal
priority; this changes only the benchmark process. The script does not change
drivers, game settings, saves, caches or system security settings.

Compare per-case timing distributions across both runs, including small/empty
controls and fresh-map costs. These are isolated CPU operation measurements,
not claims of an FPS increase. Native rendering and visual equivalence remain
separate validation work before promoting a change to gameplay.
