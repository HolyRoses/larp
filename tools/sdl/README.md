# Source-built SDL runtime with GameInput

The larp Rust build does not compile SDL. Use this builder explicitly, then use
`package-runtime.py` in packaging instead of inheriting `bin/SDL3.dll` from an
older package. No binary, SDK, or installer is committed here.

The builder downloads hash-pinned SDL 3.4.20 sources at commit
`f00dc919ca35b9756316e86c4777392de442f9b2` and Microsoft.GameInput 3.5.283. It
extracts the public GameInput v3 header and its complete leading MIT notice,
compiles SDL with that header first on its include path, validates it with C++,
and retains GameInput, WGI, HIDAPI and XInput. SDL's stock C-only header probe cannot validate the modern C++ header,
so `HAVE_GAMEINPUT_H` is overridden only alongside a mandatory C++ assertion.
No SDL controller logic is patched. A local capability export
`LARP_SDL_GameInputSDKVersion()` reports the SDK API version without loading a
Windows GameInput runtime or opening any controllers.

Requires Python 3.12+ and CMake. Windows builds require Visual Studio 2022 C++
tools and the Windows SDK. macOS/Linux cross builds require clang-cl, lld-link,
LLVM resource/manifest tools, make, and an existing cargo-xwin SDK (including
MSVC C++ headers/libraries). The tool doesn't install system compilers or a
GameInput runtime. Always use a fresh work/output folder; downloads are verified
against embedded SHA-256 hashes before extraction.

Cargo never downloads SDL or GameInput. For an offline SDL build, preseed a
fresh `--work` directory with `sdl-source.tar.gz` and `gameinput.nupkg` from the
pinned URLs and SHA-256 values in `ASSETS` in `build-sdl.py`, then pass
`--offline`. Both archives are verified before extraction; verified cached
archives are also reused during an online build. A missing offline archive or
unavailable download fails with the exact archive path, URL, checksum and
recovery instructions. A bad checksum fails without trying another runtime or
system SDL. Failed downloads leave no cache entry.

Windows:

```powershell
python tools/sdl/build-sdl.py --work C:/build/sdl-gameinput --output C:/build/sdl-runtime
```

macOS/Linux with an existing cargo-xwin SDK:

```sh
python3 tools/sdl/build-sdl.py \
  --work /private/tmp/sdl-gameinput-build \
  --output /private/tmp/sdl-gameinput-runtime \
  --xwin "$HOME/Library/Caches/cargo-xwin/xwin"
```

A build output contains SDL3.dll, its build/asset/hash manifest, and licenses.
Package it into a new executable folder:

```sh
python3 tools/sdl/package-runtime.py \
  --sdl-dir /private/tmp/sdl-gameinput-runtime --destination /path/to/new-package/bin
```

Exclude `SDL3.dll`, `SDL3-build.json`, `SDL-LICENSE.txt` and
`GameInput-header-LICENSE.txt` when cloning an old runtime folder. The packaging
helper rejects a mismatched hash, absent modern SDK metadata/capability export,
missing WGI/HIDAPI, wrong architecture, missing/truncated GameInput header
license, or an already populated SDL destination.
It never silently falls back to an inherited DLL. Include the manifest in the
release's build records. Existing Rust/shader build commands are unchanged.

The input loader recognizes the original legacy SDK DLL by an exact BLAKE3
fingerprint and reports that its desktop GameInput backend is unavailable. A
builder-marked API 0 DLL gets the same diagnosis. An unmarked third-party DLL
remains **unknown**, since absent metadata alone doesn't prove it is unusable;
it can still pass real GameInput pad/capability verification. Unknown-build
failures point to this source builder. A modern marker still requires successful
runtime/controller verification; WGI fallback and native PlayStation priority
are retained. No new environment variables or game settings are introduced.

The SDL license is zlib. `GameInput-header-LICENSE.txt` contains the complete
MIT notice from `native/include/GameInput.h` in the pinned GameInput package,
including its copyright, permission condition and warranty disclaimer. The
builder verifies that notice against a pinned SHA-256 and records its source
and hash in the build manifest. The packager requires the same verified notice
before copying any runtime files; older manifests remain usable when the full
verified notice is present.

The NuGet package's separate `LICENSE.txt` contains Microsoft GameInput
redistributable terms, rather than the header's MIT notice, and is not substituted
for it. The builder does not extract or distribute the GameInput runtime or
MSI.

Build output is not evidence of physical input/rumble correctness: run the
controller probe on native Windows and test both GameInput and WGI, followed by
native PlayStation startup selection.
