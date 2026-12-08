# GameInput-first Xbox backend

Xbox controllers use SDL GameInput first, with Windows.Gaming.Input (WGI) as a
fallback. The source-build and packaging tools provide a compatible SDL runtime.

## Startup selection

A responsive PlayStation native HID calibration probe wins before SDL loads.
Stale paired/offline Sony device entries do not override a live Xbox controller.
Otherwise a controller found by the existing startup XInput scan requests SDL
GameInput first. Other/no controllers keep ordinary SDL defaults. Prompts and
the input reader still share one startup decision. Restart when changing family.

The GameInput attempt disables competing SDL backends (including GameInput raw
reports). It verifies an openable, connected GameInput pad reporting trigger
rumble within 1500 ms. Temporary probe handles close before gameplay starts.
On failure SDL quits fully before initialization with the existing WGI profile.
If SDL itself is unavailable, the existing native XInput fallback remains.
There is no backend switching during gameplay. Existing trigger-effect mapping,
retry/stop behavior, menu option and single-SDL-controller restriction remain.

The log records `host pads: SDL backend selected`, including `selected`,
`fallback` and `verified`. `selected=GameInput` confirms selection;
`GameInputFirst` names only the requested policy. WGI failures retain both reasons.

## SDL build capability

Our source builder exports `LARP_SDL_GameInputSDKVersion()` from the DLL. API 0
or the exact original legacy DLL fingerprint produces an explicit unsupported
SDK warning and WGI fallback. Modern metadata still requires actual device
verification. An unfamiliar unmarked DLL remains unknown and is not rejected
merely because metadata is absent. Unknown-build failures point to the builder.
The optional SDK marker query initializes no input or Windows GameInput runtime.

SDL's GUID driver signature identifies the GameInput provider because SDL has
no public backend-name query; unknown signatures do not pass verification.
The signature follows SDL 3.4.20. A future convention change may conservatively
fall back to WGI until the check is updated.

## Source build and packaging

See [tools/sdl/README.md](../tools/sdl/README.md). The builder downloads SHA-256
pinned SDL 3.4.20 sources and Microsoft.GameInput 3.5.283 public v3 headers,
requires a modern C++ header check, and keeps GameInput, WGI and HIDAPI enabled.
No SDK/runtime/DLL/installer is committed. No Windows runtime is installed.
The packaging helper requires the matching DLL hash, architecture, SDK marker
and feature manifest, rather than inheriting an old SDL DLL from a prior ZIP.
No new Cargo dependencies, environment variables or game settings are added.
Only startup does the bounded probe/fingerprint work; the polling loop is unchanged.
Cache impact: NONE.

## Test coverage

Unit tests cover initialization failures, provider and capability checks,
handle cleanup, backend hints and SDK classification. Backend selection alone
does not establish an FPS or latency improvement.
