//! Host pads through SDL3's gamepad API. Native PlayStation HID is selected
//! before this reader starts when a PlayStation pad is detected. Otherwise
//! Xbox pads detected through XInput try GameInput, then WGI. Other pads
//! use SDL defaults, including PlayStation devices the native HID probe cannot open.
//! `SDL3.dll` is loaded at run time from the folder `LARP_SDL_PATH` names,
//! else from beside the executable; without it, or when SDL's gamepads do
//! not start, the pads come from XInput (`super::host`). The keyboard is
//! read as with XInput (`host::keys`).
//!
//! One thread owns SDL. It starts it, then every [`TICK`] updates the pads,
//! opens those that came and closes those that went, writes each slot's
//! state into a snapshot, and applies the motor speeds the title asked for.
//! [`Sdl::pad`] reads the snapshot and never calls SDL. Pads take the lowest
//! free slot in the order SDL lists them (the order they connected); a slot
//! is free again when its pad goes. A pad beyond the slots gets one when
//! one is free.
//!
//! SDL has no packet number: the thread counts the changes of each pad's
//! state it sees, and that count stands in for XInput's in the counters and
//! the edge lines ([`super::Packets`]): it rises by more than one between
//! two polls when the pad changed more than once between them.
//!
//! SDL's video subsystem is not started, so SDL makes no window to show;
//! its joystick code makes message-only windows, which no enumeration of
//! windows lists.

use std::ffi::{CStr, c_char, c_int, c_void};
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::mpsc::{RecvTimeoutError, SyncSender};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
};

use super::{
    A, B, DOWN, KeyState, LEFT, LEFT_SHOULDER, LEFT_STICK, MENU, PADS, Packets, PadState, RIGHT,
    RIGHT_SHOULDER, RIGHT_STICK, Rumbler, Source, UP, VIEW, X, Y, LastInput, host, lock, xbox_triggers,
};

mod build_support;

/// The thread's period. XInput is read at each poll (`super::POLL`, 8 ms);
/// a snapshot is at most this much older than SDL's state when a poll
/// reads it.
const TICK: Duration = Duration::from_millis(1);
/// How long the hub's start waits for SDL to start before it gives up on it.
const START_WAIT: Duration = Duration::from_secs(10);
/// SDL runs a rumble for a duration; the title, as XInput, sets a speed
/// that holds until the next. A speed is sent for this long and sent again
/// after [`RUMBLE_RESEND`] (SDL then only moves its end), so it holds until
/// the title changes it, and ends by itself should this thread stop.
const RUMBLE_HOLD_MS: u32 = 2000;
const RUMBLE_RESEND: Duration = Duration::from_secs(1);
// Keep SDL's rumble timeout short in case an explicit stop fails.
const TRIGGER_RUMBLE_HOLD_MS: u32 = 250;
const TRIGGER_RUMBLE_RESEND: Duration = Duration::from_millis(125);
const TRIGGER_RUMBLE_RETRY: Duration = Duration::from_millis(16);
/// A trigger at least this far down (of 32767) counts as down in the edge
/// lines: half way, as XInput's 128 of 255.
const TRIGGER_DOWN: i16 = 16384;

const SDL_INIT_GAMEPAD: u32 = 0x2000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Backend {
    Default,
    GameInputFirst,
    GameInput,
    Wgi,
}

const GAMEINPUT_DISCOVERY: Duration = Duration::from_millis(1500);

/// `SDL_GamepadButton` by position (south: Xbox A, PlayStation cross), and
/// our bit for it. Touchpad click (20) maps to `VIEW` alongside Back (4),
/// matching native PlayStation HID (`super::playstation`). Not given to the
/// title: guide, paddles, misc.
const BUTTONS: [(c_int, u32); 15] = [
    (0, A), // south
    (1, B), // east
    (2, X), // west
    (3, Y), // north
    (4, VIEW),
    (6, MENU), // start
    (7, LEFT_STICK),
    (8, RIGHT_STICK),
    (9, LEFT_SHOULDER),
    (10, RIGHT_SHOULDER),
    (11, UP),
    (12, DOWN),
    (13, LEFT),
    (14, RIGHT),
    (20, VIEW), // touchpad click
];
/// `SDL_GamepadAxis`: left x and y, right x and y, left and right trigger.
const AXES: usize = 6;

/// SDL's hints for a process that is not SDL's app, set before it starts
/// (`SDL_hints.h`).
const HINTS: [(&CStr, &CStr); 3] = [
    // SDL would set the system timer to 1 ms for the process: the title's
    // timing would then differ with SDL3.dll there or not.
    (c"SDL_TIMER_RESOLUTION", c"0"),
    // SDL would turn SIGINT and SIGTERM into a quit event nobody here reads
    // (documented for POSIX; set wherever).
    (c"SDL_NO_SIGNAL_HANDLERS", c"1"),
    // The pads are read whatever window has focus, as XInput reads them;
    // focus is the layer's to judge (the keyboard's).
    (c"SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS", c"1"),
];

// The tested Xbox wireless-adapter path needs Windows.Gaming.Input:
// XInput supplies body rumble but rejects SDL's trigger motor requests.
// These are the same backend settings validated in the gameplay build.
const WGI_HINTS: [(&CStr, &CStr); 7] = [
    (c"SDL_JOYSTICK_HIDAPI", c"0"),
    (c"SDL_JOYSTICK_RAWINPUT", c"0"),
    (c"SDL_XINPUT_ENABLED", c"0"),
    (c"SDL_JOYSTICK_DIRECTINPUT", c"0"),
    (c"SDL_JOYSTICK_GAMEINPUT", c"0"),
    (c"SDL_JOYSTICK_WGI", c"1"),
    (c"SDL_JOYSTICK_GAMEINPUT_RAW", c"0"),
];

const GAMEINPUT_HINTS: [(&CStr, &CStr); 7] = [
    (c"SDL_JOYSTICK_HIDAPI", c"0"),
    (c"SDL_JOYSTICK_RAWINPUT", c"0"),
    (c"SDL_XINPUT_ENABLED", c"0"),
    (c"SDL_JOYSTICK_DIRECTINPUT", c"0"),
    (c"SDL_JOYSTICK_GAMEINPUT", c"1"),
    (c"SDL_JOYSTICK_WGI", c"0"),
    (c"SDL_JOYSTICK_GAMEINPUT_RAW", c"0"),
];

type Gamepad = *mut c_void;
type Export = unsafe extern "system" fn() -> isize;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Guid { data: [u8; 16] }

impl Guid {
    // SDL 3.4.20's driver signature in SDL_CreateJoystickGUID. There is no
    // public backend-query API; unknown signatures are never accepted as GI.
    fn backend(self) -> &'static str {
        match self.data[14] {
            b'g' => "GameInput",
            b'w' => "WGI",
            b'x' => "XInput",
            b'r' => "RawInput",
            b'h' => "HIDAPI",
            _ => "unknown",
        }
    }
}

/// The SDL functions used, with their signatures from SDL 3.4's headers.
macro_rules! api {
    ($($field:ident: $name:literal => $ty:ty,)*) => {
        struct Api {
            build_support: build_support::Support,
            $($field: $ty,)*
        }

        impl Api {
            fn bind(find: impl Fn(&CStr) -> Result<Export, String>) -> Result<Api, String> {
                Ok(Api {
                    build_support: build_support::Support::Unknown,
                    $($field: {
                        let f = find($name)?;
                        // SAFETY: SDL's export of that name, of that signature.
                        unsafe { std::mem::transmute::<Export, $ty>(f) }
                    },)*
                })
            }
        }
    };
}

api! {
    get_version: c"SDL_GetVersion" => unsafe extern "C" fn() -> c_int,
    set_main_ready: c"SDL_SetMainReady" => unsafe extern "C" fn(),
    set_hint: c"SDL_SetHint" => unsafe extern "C" fn(*const c_char, *const c_char) -> bool,
    set_hint_priority: c"SDL_SetHintWithPriority" => unsafe extern "C" fn(*const c_char, *const c_char, c_int) -> bool,
    init: c"SDL_Init" => unsafe extern "C" fn(u32) -> bool,
    quit: c"SDL_Quit" => unsafe extern "C" fn(),
    get_error: c"SDL_GetError" => unsafe extern "C" fn() -> *const c_char,
    clear_error: c"SDL_ClearError" => unsafe extern "C" fn() -> bool,
    free: c"SDL_free" => unsafe extern "C" fn(*mut c_void),
    set_joystick_events_enabled: c"SDL_SetJoystickEventsEnabled" => unsafe extern "C" fn(bool),
    set_gamepad_events_enabled: c"SDL_SetGamepadEventsEnabled" => unsafe extern "C" fn(bool),
    update_gamepads: c"SDL_UpdateGamepads" => unsafe extern "C" fn(),
    get_gamepads: c"SDL_GetGamepads" => unsafe extern "C" fn(*mut c_int) -> *mut u32,
    open_gamepad: c"SDL_OpenGamepad" => unsafe extern "C" fn(u32) -> Gamepad,
    close_gamepad: c"SDL_CloseGamepad" => unsafe extern "C" fn(Gamepad),
    gamepad_connected: c"SDL_GamepadConnected" => unsafe extern "C" fn(Gamepad) -> bool,
    get_gamepad_name: c"SDL_GetGamepadName" => unsafe extern "C" fn(Gamepad) -> *const c_char,
    get_gamepad_guid: c"SDL_GetGamepadGUIDForID" => unsafe extern "C" fn(u32) -> Guid,
    get_gamepad_type: c"SDL_GetGamepadType" => unsafe extern "C" fn(Gamepad) -> c_int,
    get_gamepad_button: c"SDL_GetGamepadButton" => unsafe extern "C" fn(Gamepad, c_int) -> bool,
    get_gamepad_axis: c"SDL_GetGamepadAxis" => unsafe extern "C" fn(Gamepad, c_int) -> i16,
    rumble_gamepad: c"SDL_RumbleGamepad" => unsafe extern "C" fn(Gamepad, u16, u16, u32) -> bool,
    get_gamepad_properties: c"SDL_GetGamepadProperties" => unsafe extern "C" fn(Gamepad) -> u32,
    get_boolean_property: c"SDL_GetBooleanProperty" => unsafe extern "C" fn(u32, *const c_char, bool) -> bool,
    rumble_gamepad_triggers: c"SDL_RumbleGamepadTriggers" => unsafe extern "C" fn(Gamepad, u16, u16, u32) -> bool,
}

impl Api {
    /// `SDL3.dll` from `LARP_SDL_PATH`'s folder or the executable's, and its
    /// path.
    fn load() -> Result<(Api, PathBuf), String> {
        let folder = match larp_core::config::env_path("LARP_SDL_PATH") {
            Some(folder) => folder,
            None => std::env::current_exe()
                .map_err(|e| format!("no SDL3.dll: the executable's folder is not known ({e})"))?
                .parent()
                .map(PathBuf::from)
                .unwrap_or_default(),
        };
        let path = folder.join("SDL3.dll");
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: a terminated path.
        let module = unsafe { LoadLibraryW(wide.as_ptr()) };
        if module.is_null() {
            return Err(format!(
                "SDL3.dll not loaded from {} ({}; LARP_SDL_PATH names its folder)",
                path.display(),
                std::io::Error::last_os_error()
            ));
        }
        let mut api = Api::bind(|name| {
            // SAFETY: a loaded module and a terminated name.
            unsafe { GetProcAddress(module, name.as_ptr().cast()) }
                .ok_or_else(|| format!("{} has no {}", path.display(), name.to_string_lossy()))
        })?;
        api.build_support = build_support::inspect(module, &path);
        Ok((api, path))
    }

    /// SDL's message for the last error on this thread.
    fn error(&self) -> String {
        // SAFETY: SDL's own string, valid until its next call on this thread.
        unsafe { text((self.get_error)()) }
    }

    /// The pads SDL lists now, in the order they connected; `None` when SDL
    /// fails to say.
    fn gamepads(&self) -> Option<Vec<u32>> {
        let mut count = 0;
        // SAFETY: room for the count.
        let list = unsafe { (self.get_gamepads)(&mut count) };
        if list.is_null() {
            return None;
        }
        // SAFETY: SDL's array of `count` ids, freed with SDL_free.
        let ids = unsafe { std::slice::from_raw_parts(list, count.max(0) as usize) }.to_vec();
        // SAFETY: as above.
        unsafe { (self.free)(list.cast()) };
        Some(ids)
    }
}

/// A C string of SDL's, or "" for none.
///
/// # Safety
/// `s` is null or a terminated string.
unsafe fn text(s: *const c_char) -> String {
    if s.is_null() {
        String::new()
    } else {
        // SAFETY: the caller's.
        unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned()
    }
}

/// SDL_GamepadType from SDL 3.4 headers. Do not infer a family
/// from a device name, or classify unrelated/unknown types as Nintendo.
fn input_kind(gamepad_type: c_int) -> LastInput {
    const NINTENDO_SWITCH_PRO: c_int = 7;
    const NINTENDO_SWITCH_JOYCON_PAIR: c_int = 10;
    match gamepad_type {
        NINTENDO_SWITCH_PRO | NINTENDO_SWITCH_JOYCON_PAIR => LastInput::NintendoPad,
        _ => LastInput::Pad,
    }
}

/// A slot's pad as the poll reads it.
#[derive(Clone, Copy)]
struct Snapshot {
    state: PadState,
    input: LastInput,
    /// What is down, in [`Packets`]' layout.
    down: u32,
    /// The changes of the slot's state the thread has seen.
    changes: u32,
}

/// Between the thread and the source.
struct Shared {
    pads: Mutex<[Option<Snapshot>; PADS]>,
    /// The motor speeds the title asked for last per slot (low, high) that
    /// the thread has not sent yet.
    rumble: Mutex<[Option<(u16, u16)>; PADS]>,
}

/// The source: SDL's pads, the keyboard as with XInput.
pub(super) struct Sdl {
    shared: Arc<Shared>,
    packets: Packets,
}

impl Source for Sdl {
    fn pad(&mut self, slot: usize) -> Option<PadState> {
        let Some(pad) = lock(&self.shared.pads)[slot] else {
            self.packets.gone(slot);
            return None;
        };
        self.packets.read_as(slot, pad.changes, pad.down, &pad.state, pad.input);
        Some(pad.state)
    }

    fn keys(&mut self) -> Vec<KeyState> {
        host::keys()
    }

    /// Leaves the speeds for the thread, which owns SDL.
    fn rumbler(&self) -> Rumbler {
        let shared = self.shared.clone();
        Box::new(move |slot, low, high| lock(&shared.rumble)[slot] = Some((low, high)))
    }
}

/// Starts SDL on a thread of its own and, once its gamepads run and the pads
/// there are open, the source over them; why not, when it does not start.
pub(super) fn start(backend: Backend) -> Result<Box<dyn Source>, String> {
    let shared = Arc::new(Shared {
        pads: Mutex::new([None; PADS]),
        rumble: Mutex::new([None; PADS]),
    });
    // Unbuffered: a thread that starts after the wait gave up finds no one
    // to tell, and stops SDL.
    let (ready, started) = std::sync::mpsc::sync_channel(0);
    let theirs = shared.clone();
    std::thread::spawn(move || {
        larp_tracy::thread_name("gameinput: sdl");
        run(ready, &theirs, backend);
    });
    match started.recv_timeout(START_WAIT) {
        Ok(Ok(what)) => {
            tracing::info!("host pads: from {what}");
            Ok(Box::new(Sdl {
                shared,
                packets: Packets::default(),
            }))
        }
        Ok(Err(why)) => Err(why),
        Err(RecvTimeoutError::Timeout) => Err(format!(
            "SDL's gamepads did not start within {} s",
            START_WAIT.as_secs()
        )),
        Err(RecvTimeoutError::Disconnected) => Err("SDL's thread ended before SDL started".into()),
    }
}

/// SDL loaded, its hints set and its gamepads started.
fn sdl(backend: Backend) -> Result<(Api, String), String> {
    let (api, path) = Api::load()?;
    let selection = select_backend(&api, backend, |api| discover_gameinput(api, GAMEINPUT_DISCOVERY))?;
    // SAFETY: SDL initialized on this thread.
    let version = unsafe { (api.get_version)() };
    let what = format!(
        "SDL {}.{}.{} ({}); {}",
        version / 1_000_000,
        version / 1000 % 1000,
        version % 1000,
        path.display(),
        match selection.backend {
            Backend::Default => "automatic backend selection",
            Backend::GameInput => "GameInput verified",
            Backend::Wgi => "Windows.Gaming.Input requested",
            Backend::GameInputFirst => unreachable!("selection resolves the policy"),
        }
    );
    tracing::info!(requested = ?backend, selected = ?selection.backend,
        fallback = ?selection.fallback, verified = ?selection.verified,
        "host pads: SDL backend selected");
    Ok((api, what))
}

fn initialize(api: &Api, backend: Backend) -> Result<String, String> {
    let hints: &[(&CStr, &CStr)] = match backend {
        Backend::Default => &[],
        Backend::GameInput => &GAMEINPUT_HINTS,
        Backend::Wgi => &WGI_HINTS,
        Backend::GameInputFirst => {
            return Err("resolve the GameInput-first policy before initialization".into());
        }
    };
    // SAFETY: SDL's functions, called on the one thread that calls SDL, with
    // terminated strings.
    unsafe {
        // SDL_Init refuses a process whose entry point is not SDL's without it.
        (api.set_main_ready)();
        for (name, value) in HINTS {
            (api.set_hint)(name.as_ptr(), value.as_ptr());
        }
        for &(name, value) in hints {
            // SDL_HINT_OVERRIDE = 2: do not silently let an inherited hint
            // select the XInput backend that cannot drive these motors.
            if !(api.set_hint_priority)(name.as_ptr(), value.as_ptr(), 2) {
                return Err(format!(
                    "cannot set {}: {}",
                    name.to_string_lossy(),
                    api.error()
                ));
            }
        }

        (api.clear_error)();
        let initialized = (api.init)(SDL_INIT_GAMEPAD);
        let startup_error = api.error();

        if !initialized {
            (api.quit)();
            let why = startup_error;
            return Err(format!("SDL's gamepads did not start: {why}"));
        }
        // Nothing reads SDL's events here: the state is read from the pads.
        (api.set_joystick_events_enabled)(false);
        (api.set_gamepad_events_enabled)(false);
        Ok(startup_error)
    }
}

#[derive(Debug)]
struct Selection {
    backend: Backend,
    fallback: Option<String>,
    verified: Option<String>,
}

/// No slots or device-info callbacks are published until this finishes.
/// Each failed initialized attempt is fully shut down before WGI starts.
fn select_backend(
    api: &Api,
    requested: Backend,
    mut verify: impl FnMut(&Api) -> Result<String, String>,
) -> Result<Selection, String> {
    if !matches!(requested, Backend::GameInputFirst | Backend::GameInput) {
        initialize(api, requested)?;
        return Ok(Selection {
            backend: requested,
            fallback: None,
            verified: None,
        });
    }
    let why = if let Some(reason) = api.build_support.unsupported_reason() {
        reason.to_owned()
    } else {
        match initialize(api, Backend::GameInput) {
            Err(why) => why, // initialize already quits after an SDL_Init failure
            Ok(startup_error) => {
                match verify(api) {
                    Ok(pad) => {
                        return Ok(Selection {
                            backend: Backend::GameInput,
                            fallback: None,
                            verified: Some(pad),
                        });
                    }
                    Err(why) => {
                        // SAFETY: SDL initialized here; all probe pad handles closed.
                        unsafe { (api.quit)() };
                        if startup_error.is_empty() {
                            why
                        } else {
                            format!("{why}; SDL startup message: {startup_error}")
                        }
                    }
                }
            }
        }
    };
    let why = if api.build_support == build_support::Support::Unknown {
        format!(
            "{why}; SDL's GameInput SDK build information is unavailable; use tools/sdl/build-sdl.py for a verified build"
        )
    } else {
        why
    };
    if requested == Backend::GameInput {
        return Err(why);
    }
    tracing::warn!(reason = %why, "host pads: GameInput unavailable or unsuitable; falling back to WGI");
    initialize(api, Backend::Wgi)
        .map_err(|error| format!("GameInput: {why}; WGI fallback: {error}"))?;
    Ok(Selection {
        backend: Backend::Wgi,
        fallback: Some(why),
        verified: None,
    })
}

/// A temporary opened pad; probes never leave a handle across SDL_Quit.
struct ProbePad<'a> {
    api: &'a Api,
    handle: Gamepad,
}
impl Drop for ProbePad<'_> {
    fn drop(&mut self) {
        // SAFETY: this guard owns the opened gamepad, on the SDL thread.
        unsafe { (self.api.close_gamepad)(self.handle) };
    }
}

fn gameinput_candidate(api: &Api) -> Result<String, String> {
    let ids = api
        .gamepads()
        .ok_or_else(|| format!("SDL cannot list gamepads: {}", api.error()))?;
    let mut reason = "no GameInput gamepad was enumerated".to_owned();
    for id in ids {
        // SAFETY: an ID SDL just listed, its GUID returned by value.
        let guid = unsafe { (api.get_gamepad_guid)(id) };
        if guid.data[14] != b'g' {
            reason = format!("SDL enumerated {} instead of GameInput", guid.backend());
            continue;
        }
        let handle = unsafe { (api.open_gamepad)(id) };
        if handle.is_null() {
            reason = format!("cannot open GameInput gamepad: {}", api.error());
            continue;
        }
        let pad = ProbePad { api, handle };
        let (connected, supported, name) = unsafe {
            (
                (api.gamepad_connected)(pad.handle),
                (api.get_boolean_property)(
                    (api.get_gamepad_properties)(pad.handle),
                    c"SDL.joystick.cap.trigger_rumble".as_ptr(),
                    false,
                ),
                text((api.get_gamepad_name)(pad.handle)),
            )
        };
        if connected && supported {
            return Ok(format!(
                "id={id} {name}: GameInput GUID and trigger-rumble capability verified"
            ));
        }
        reason = format!(
            "GameInput gamepad {name:?}: connected={connected}, trigger_rumble={supported}"
        );
    }
    Err(reason)
}

fn discover_gameinput(api: &Api, timeout: Duration) -> Result<String, String> {
    let started = Instant::now();
    loop {
        pump();
        // SAFETY: SDL owner thread; no gamepad slots published yet.
        unsafe { (api.update_gamepads)() };
        match gameinput_candidate(api) {
            Ok(pad) => return Ok(pad),
            Err(why) if started.elapsed() >= timeout => {
                return Err(format!(
                    "{why} ({} ms discovery limit)",
                    timeout.as_millis()
                ));
            }
            Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}

/// A pad SDL opened, in a slot.
struct Pad {
    id: u32,
    gamepad: Gamepad,
    name: String,
    input: LastInput,
    raw: Raw,
    /// The speeds being held, and when they were last sent.
    rumble: Option<((u16, u16), Instant)>,
    trigger_support: Option<bool>,
    trigger_rumble: Option<([u16; 2], Instant)>,
    trigger_rumble_refused: bool,
    /// Last failed request; throttle retries without acknowledging a failed stop.
    trigger_retry: Option<([u16; 2], Instant)>,
}

impl Pad {
    fn check_trigger_support(&mut self, api: &Api) -> bool {
        // SAFETY: an open gamepad and SDL's gamepad trigger-rumble property name.
        let supported = unsafe {
            let properties = (api.get_gamepad_properties)(self.gamepad);
            (api.get_boolean_property)(
                properties,
                c"SDL.joystick.cap.trigger_rumble".as_ptr(),
                false,
            )
        };
        if self.trigger_support.replace(supported) != Some(supported) {
            tracing::info!(pad = %self.name, supported, "Xbox Impulse Triggers: SDL trigger rumble support");
        }
        supported
    }

    fn rumble_triggers(&mut self, api: &Api, speeds @ [left, right]: [u16; 2]) {
        let stop = speeds == [0; 2];
        if self.trigger_retry.is_some_and(|(failed, at)| failed == speeds && at.elapsed() < TRIGGER_RUMBLE_RETRY) {
            return;
        }
        let previous = self.trigger_rumble.map_or([0; 2], |(speeds, _)| speeds);
        let send = match self.trigger_rumble {
            Some((last, sent)) => speeds != last || sent.elapsed() >= TRIGGER_RUMBLE_RESEND,
            None => !stop || self.trigger_retry.is_some(),
        };
        if !send {
            return;
        }
        // SAFETY: an open gamepad, called from the SDL thread.
        let sent = unsafe {
            (api.rumble_gamepad_triggers)(
                self.gamepad,
                left,
                right,
                if stop { 0 } else { TRIGGER_RUMBLE_HOLD_MS },
            )
        };
        if !sent {
            self.trigger_retry = Some((speeds, Instant::now()));
            if !self.trigger_rumble_refused {
                self.trigger_rumble_refused = true;
                tracing::warn!(pad = %self.name, "Xbox Impulse Triggers: SDL refused trigger rumble: {}", api.error());
            }
            return;
        }
        self.trigger_retry = None;
        if xbox_triggers::log_enabled() && (previous[0] == 0, previous[1] == 0) != (left == 0, right == 0) {
            tracing::info!(left, right, "Xbox Impulse Triggers: SDL motor state changed");
        }
        self.trigger_rumble = (!stop).then(|| (speeds, Instant::now()));
    }

    fn close(mut self, api: &Api) {
        // Force a final attempt even if a previous stop just failed.
        if let Some((_, at)) = &mut self.trigger_retry {
            *at = Instant::now() - TRIGGER_RUMBLE_RETRY;
        }
        self.rumble_triggers(api, [0; 2]);
        // SAFETY: an open gamepad, closed once.
        unsafe {
            if self.rumble.is_some() {
                (api.rumble_gamepad)(self.gamepad, 0, 0, 0);
            }
            (api.close_gamepad)(self.gamepad);
        }
    }
}

/// A pad's state as SDL gives it: our button bits, the axes.
#[derive(Clone, Copy, Default, PartialEq)]
struct Raw {
    buttons: u32,
    axes: [i16; AXES],
}

fn buttons_from(mut pressed: impl FnMut(c_int) -> bool) -> u32 {
    BUTTONS
        .iter()
        .filter(|&&(button, _)| pressed(button))
        .fold(0, |all, (_, bit)| all | bit)
}

impl Raw {
    fn read(api: &Api, gamepad: Gamepad) -> Raw {
        // SAFETY: an open gamepad and SDL's button and axis numbers.
        unsafe {
            Raw {
                buttons: buttons_from(|button| (api.get_gamepad_button)(gamepad, button)),
                axes: std::array::from_fn(|axis| (api.get_gamepad_axis)(gamepad, axis as c_int)),
            }
        }
    }

    /// Raw values, no dead zone, as XInput's (`host::convert`): sticks -1
    /// to 1 with up positive (SDL's y is positive down), triggers 0 to 1.
    fn state(&self) -> PadState {
        let [
            left_x,
            left_y,
            right_x,
            right_y,
            left_trigger,
            right_trigger,
        ] = self.axes.map(f32::from);
        let stick = |v: f32| (v / 32767.0).clamp(-1.0, 1.0);
        let trigger = |v: f32| (v / 32767.0).clamp(0.0, 1.0);
        PadState {
            buttons: self.buttons,
            left_trigger: trigger(left_trigger),
            right_trigger: trigger(right_trigger),
            left_x: stick(left_x),
            left_y: stick(-left_y),
            right_x: stick(right_x),
            right_y: stick(-right_y),
        }
    }

    /// What is down, in [`Packets`]' layout: XInput's button bits, the
    /// triggers past half way above them.
    fn down(&self) -> u32 {
        u32::from(host::xinput_buttons(self.buttons))
            | u32::from(self.axes[4] >= TRIGGER_DOWN) << 16
            | u32::from(self.axes[5] >= TRIGGER_DOWN) << 17
    }
}

/// What the thread keeps across ticks.
struct Thread<'a> {
    api: Api,
    shared: &'a Shared,
    effects: Option<&'a Mutex<xbox_triggers::Effects>>,
    pads: [Option<Pad>; PADS],
    /// Per slot, the changes of its state seen, a pad coming counting as
    /// one: it only rises, whichever pad is in the slot.
    changes: [u32; PADS],
    /// Pads SDL did not open, not tried again while it lists them.
    refused: Vec<u32>,
    /// SDL refused a rumble (said once).
    rumble_refused: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RunState {
    Idle,
    Running,
    Stopping,
    Stopped,
}

static RUN_STATE: Mutex<RunState> = Mutex::new(RunState::Idle);
static STOPPED: Condvar = Condvar::new();

/// Lets SDL stop its motors on its own thread before the process exits.
pub(super) fn shutdown() {
    let mut state = lock(&RUN_STATE);
    match *state {
        RunState::Idle => *state = RunState::Stopped,
        RunState::Running => *state = RunState::Stopping,
        RunState::Stopping | RunState::Stopped => {}
    }
    let (_state, _) = STOPPED
        .wait_timeout_while(state, Duration::from_millis(250), |state| {
            *state == RunState::Stopping
        })
        .unwrap_or_else(PoisonError::into_inner);
}

/// The thread that owns SDL: starts it, tells `ready` how it went, then
/// ticks until shutdown.
fn run(ready: SyncSender<Result<String, String>>, shared: &Shared, backend: Backend) {
    let (api, what) = match sdl(backend) {
        Ok(started) => started,
        Err(why) => {
            let _ = ready.send(Err(why));
            return;
        }
    };
    let mut thread = Thread {
        api,
        shared,
        effects: xbox_triggers::hook_ready().then(|| &*xbox_triggers::EFFECTS),
        pads: [const { None }; PADS],
        changes: [0; PADS],
        refused: Vec::new(),
        rumble_refused: false,
    };
    let started = {
        let mut state = lock(&RUN_STATE);
        if *state == RunState::Idle {
            *state = RunState::Running;
            true
        } else {
            false
        }
    };
    if started {
        // The first poll sees the pads there are.
        thread.tick();
        if ready.send(Ok(what)).is_ok() {
            while *lock(&RUN_STATE) == RunState::Running {
                std::thread::sleep(TICK);
                thread.tick();
            }
        }
    } else {
        let _ = ready.send(Err("SDL stopped during startup".into()));
    }
    thread.stop();
    *lock(&RUN_STATE) = RunState::Stopped;
    STOPPED.notify_all();
}

impl Thread<'_> {
    fn tick(&mut self) {
        pump();
        // SAFETY: SDL's call, on its thread.
        unsafe { (self.api.update_gamepads)() };
        let (only_pad, connection_changed) = self.plug();
        let input_changed = self.read();
        let selection_changed = self.rumble_triggers(only_pad);
        let topology_changed = connection_changed || selection_changed;
        if topology_changed || input_changed {
            self.publish_pads(topology_changed);
        }
        self.rumble();
    }

    /// Updates open pads and returns the sole listed gamepad's ID and any connection change.
    fn plug(&mut self) -> (Option<u32>, bool) {
        let Some(listed) = self.api.gamepads() else {
            return (None, false);
        };
        let only_pad = match listed.as_slice() {
            [id] => Some(*id),
            _ => None,
        };
        let mut changed = false;
        for slot in 0..PADS {
            let Some(pad) = &self.pads[slot] else {
                continue;
            };
            // SAFETY: an open gamepad.
            if listed.contains(&pad.id) && unsafe { (self.api.gamepad_connected)(pad.gamepad) } {
                continue;
            }
            tracing::info!(slot, "host pads: disconnected: {}", pad.name);
            if let Some(pad) = self.pads[slot].take() {
                pad.close(&self.api);
            }
            changed = true;
        }
        self.refused.retain(|id| listed.contains(id));
        for id in listed {
            if self.refused.contains(&id) || self.pads.iter().flatten().any(|p| p.id == id) {
                continue;
            }
            let Some(slot) = self.pads.iter().position(Option::is_none) else {
                break;
            };
            // SAFETY: an id SDL listed.
            let gamepad = unsafe { (self.api.open_gamepad)(id) };
            if gamepad.is_null() {
                tracing::warn!(
                    id,
                    "host pads: SDL did not open a pad, it is left out: {}",
                    self.api.error()
                );
                self.refused.push(id);
                continue;
            }
            // SAFETY: an open gamepad; its name or null.
            let name = unsafe { text((self.api.get_gamepad_name)(gamepad)) };
            // SAFETY: this thread owns the opened SDL gamepad.
            let gamepad_type = unsafe { (self.api.get_gamepad_type)(gamepad) };
            let input = input_kind(gamepad_type);
            tracing::info!(slot, gamepad_type, ?input, "host pads: connected: {name}");
            let guid = unsafe { (self.api.get_gamepad_guid)(id) };
            tracing::info!(slot, id, backend = guid.backend(), "host pads: SDL controller backend (GUID signature)");
            let raw = Raw::read(&self.api, gamepad);
            let mut pad = Pad {
                id,
                gamepad,
                name,
                input,
                raw,
                rumble: None,
                trigger_support: None,
                trigger_rumble: None,
                trigger_rumble_refused: false,
                trigger_retry: None,
            };
            if self.effects.is_some() {
                pad.check_trigger_support(&self.api);
            }
            self.pads[slot] = Some(pad);
            self.changes[slot] = self.changes[slot].wrapping_add(1);
            changed = true;
        }
        (only_pad, changed)
    }

    /// Reads the current inputs of the open pads.
    fn read(&mut self) -> bool {
        let mut changed = false;
        for (slot, pad) in self.pads.iter_mut().enumerate() {
            let Some(pad) = pad else {
                continue;
            };
            let raw = Raw::read(&self.api, pad.gamepad);
            if raw != pad.raw {
                pad.raw = raw;
                self.changes[slot] = self.changes[slot].wrapping_add(1);
                changed = true;
            }
        }
        changed
    }

    fn publish_pads(&self, topology_changed: bool) {
        // A query after publication should see the same topology number as the SDL trace.
        let mut effects = self.effects.filter(|_| topology_changed).map(lock);
        *lock(&self.shared.pads) = std::array::from_fn(|slot| {
            self.pads[slot].as_ref().map(|pad| Snapshot {
                state: pad.raw.state(),
                input: pad.input,
                down: pad.raw.down(),
                changes: self.changes[slot],
            })
        });
        if let Some(effects) = &mut effects {
            effects.publish_topology(self.pads.each_ref().map(|pad| pad.as_ref().map(|pad| pad.id)));
        }
    }

    /// Sends the speeds the title asked for, and again those held (a request
    /// for an empty slot is dropped, as XInput's fails); 0, 0 stops.
    fn rumble(&mut self) {
        let asked = std::mem::take(&mut *lock(&self.shared.rumble));
        for (slot, pad) in self.pads.iter_mut().enumerate() {
            let Some(pad) = pad else {
                continue;
            };
            let held = pad
                .rumble
                .filter(|(_, sent)| sent.elapsed() >= RUMBLE_RESEND)
                .map(|(speeds, _)| speeds);
            let Some(speeds @ (low, high)) = asked[slot].or(held) else {
                continue;
            };
            let stop = speeds == (0, 0);
            // SAFETY: an open gamepad.
            let sent = unsafe {
                (self.api.rumble_gamepad)(
                    pad.gamepad,
                    low,
                    high,
                    if stop { 0 } else { RUMBLE_HOLD_MS },
                )
            };
            if !sent && !self.rumble_refused {
                self.rumble_refused = true;
                tracing::warn!(
                    slot,
                    "host pads: SDL refused a rumble, the pad stays still: {}",
                    self.api.error()
                );
            }
            pad.rumble = (!stop).then(|| (speeds, Instant::now()));
        }
    }

    fn rumble_triggers(&mut self, only_pad: Option<u32>) -> bool {
        let Some(effects) = self.effects else {
            return false;
        };
        // shortcut: one SDL gamepad, until the title's pad pointer can be matched to an SDL ID.
        let target = self
            .pads
            .iter_mut()
            .enumerate()
            .filter_map(|(slot, pad)| pad.as_mut().map(|pad| (slot, pad)))
            .find(|(_, pad)| Some(pad.id) == only_pad)
            .and_then(|(slot, pad)| {
                pad.check_trigger_support(&self.api)
                    .then_some(((pad.id, slot), [pad.raw.axes[4], pad.raw.axes[5]]))
            });
        let (selection_changed, wanted) = {
            let mut effects = lock(effects);
            let changed = effects.select(target.map(|(pad, _)| pad));
            (changed, target.map(|((id, _), axes)| (id, effects.levels(axes))))
        };
        for pad in self.pads.iter_mut().flatten() {
            let speeds = wanted
                .filter(|&(id, _)| id == pad.id)
                .map_or([0; 2], |(_, speeds)| speeds);
            pad.rumble_triggers(&self.api, speeds);
        }
        selection_changed
    }

    /// Closes the pads and stops SDL.
    fn stop(&mut self) {
        if let Some(effects) = self.effects {
            lock(effects).select(None);
        }
        for pad in self.pads.iter_mut().filter_map(Option::take) {
            pad.close(&self.api);
        }
        self.publish_pads(true);
        // SAFETY: SDL's call, on the thread that started it.
        unsafe { (self.api.quit)() };
    }
}

/// The messages of this thread's windows: any window SDL made on it gets
/// them here, as an app's event loop would give them.
fn pump() {
    // SAFETY: room for a message; a message taken is handed on as is.
    unsafe {
        let mut message: MSG = std::mem::zeroed();
        while PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::gameinput::{DEVICES, Device, ps5_trigger::Trigger};
    use std::cell::RefCell;

    #[derive(Debug, PartialEq, Eq)]
    enum Output {
        Triggers(u32, u16, u16, u32),
        Close(u32),
        Quit,
    }

    thread_local! {
        static CONNECTED: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
        static OUTPUT: RefCell<Vec<Output>> = const { RefCell::new(Vec::new()) };
        static GUID_SIGNATURE: std::cell::Cell<u8> = const { std::cell::Cell::new(b'g') };
        static INIT_RESULTS: RefCell<std::collections::VecDeque<bool>> = const { RefCell::new(std::collections::VecDeque::new()) };
        static TRIGGER_RESULTS: RefCell<std::collections::VecDeque<bool>> = const { RefCell::new(std::collections::VecDeque::new()) };
    }

    unsafe extern "C" fn gamepads(count: *mut c_int) -> *mut u32 {
        CONNECTED.with_borrow_mut(|ids| {
            // SAFETY: the SDL wrapper passes a valid pointer for the count.
            unsafe { *count = ids.len() as c_int };
            ids.as_mut_ptr()
        })
    }

    unsafe extern "C" fn open(id: u32) -> Gamepad {
        // The fake SDL functions use the address as an ID and never dereference it.
        std::ptr::without_provenance_mut(id as usize)
    }

    unsafe extern "C" fn connected(pad: Gamepad) -> bool {
        CONNECTED.with_borrow(|ids| ids.contains(&(pad.addr() as u32)))
    }

    unsafe extern "C" fn close(pad: Gamepad) {
        OUTPUT.with_borrow_mut(|commands| commands.push(Output::Close(pad.addr() as u32)));
    }

    unsafe extern "C" fn quit() {
        OUTPUT.with_borrow_mut(|commands| commands.push(Output::Quit));
    }

    unsafe extern "C" fn rumble(pad: Gamepad, left: u16, right: u16, duration: u32) -> bool {
        OUTPUT.with_borrow_mut(|commands| {
            commands.push(Output::Triggers(pad.addr() as u32, left, right, duration));
        });
        TRIGGER_RESULTS.with_borrow_mut(|results| results.pop_front().unwrap_or(true))
    }

    unsafe extern "C" fn version() -> c_int {
        3_004_022
    }
    unsafe extern "C" fn noop() {}
    unsafe extern "C" fn hint(_: *const c_char, _: *const c_char) -> bool {
        true
    }
    unsafe extern "C" fn hint_priority(_: *const c_char, _: *const c_char, _: c_int) -> bool {
        true
    }
    unsafe extern "C" fn init(_: u32) -> bool {
        true
    }
    unsafe extern "C" fn error() -> *const c_char {
        std::ptr::null()
    }
    unsafe extern "C" fn free(_: *mut c_void) {}
    unsafe extern "C" fn events(_: bool) {}
    unsafe extern "C" fn gamepad_type(pad: Gamepad) -> c_int {
        match pad.addr() {
            20 => 7, // Switch Pro
            23 => 10, // paired Joy-Cons
            _ => 3, // Xbox
        }
    }
    unsafe extern "C" fn name(_: Gamepad) -> *const c_char {
        std::ptr::null()
    }
    unsafe extern "C" fn button(_: Gamepad, _: c_int) -> bool {
        false
    }
    unsafe extern "C" fn axis(_: Gamepad, _: c_int) -> i16 {
        i16::MAX
    }
    unsafe extern "C" fn body_rumble(_: Gamepad, _: u16, _: u16, _: u32) -> bool {
        true
    }
    unsafe extern "C" fn properties(pad: Gamepad) -> u32 {
        pad.addr() as u32
    }
    unsafe extern "C" fn property(id: u32, _: *const c_char, _: bool) -> bool {
        id != 1
    }

    unsafe extern "C" fn yes() -> bool { true }
    unsafe extern "C" fn guid(_: u32) -> Guid {
        let mut guid = Guid::default();
        guid.data[14] = GUID_SIGNATURE.get();
        guid
    }

    fn fake_api() -> Api {
        Api {
            build_support: build_support::Support::Unknown,
            get_version: version,
            clear_error: yes,
            get_gamepad_guid: guid,
            set_main_ready: noop,
            set_hint: hint,
            set_hint_priority: hint_priority,
            init,
            quit,
            get_error: error,
            free,
            set_joystick_events_enabled: events,
            set_gamepad_events_enabled: events,
            update_gamepads: noop,
            get_gamepads: gamepads,
            open_gamepad: open,
            close_gamepad: close,
            gamepad_connected: connected,
            get_gamepad_name: name,
            get_gamepad_type: gamepad_type,
            get_gamepad_button: button,
            get_gamepad_axis: axis,
            rumble_gamepad: body_rumble,
            get_gamepad_properties: properties,
            get_boolean_property: property,
            rumble_gamepad_triggers: rumble,
        }
    }

    #[derive(Debug, PartialEq, Eq)]
    enum Startup {
        Override(String, String, c_int),
        Init(u32),
        Quit,
    }

    thread_local! {
        static STARTUP: RefCell<Vec<Startup>> = const { RefCell::new(Vec::new()) };
        static REFUSE_HINT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    unsafe extern "C" fn record_override(name: *const c_char, value: *const c_char, priority: c_int) -> bool {
        // SAFETY: initialize passes terminated, static hint names and values.
        let (name, value) = unsafe { (text(name), text(value)) };
        STARTUP.with_borrow_mut(|events| events.push(Startup::Override(name, value, priority)));
        !REFUSE_HINT.get()
    }

    unsafe extern "C" fn record_init(flags: u32) -> bool {
        STARTUP.with_borrow_mut(|events| events.push(Startup::Init(flags)));
        INIT_RESULTS.with_borrow_mut(|results| results.pop_front().unwrap_or(true))
    }

    #[test]
    fn gameplay_selects_tested_wgi_backend_before_initializing_without_video() {
        STARTUP.with_borrow_mut(Vec::clear);
        REFUSE_HINT.set(false);
        let mut api = fake_api();
        api.set_hint_priority = record_override;
        api.init = record_init;
        initialize(&api, Backend::Wgi).unwrap();
        STARTUP.with_borrow(|events| assert_eq!(events, &[
            Startup::Override("SDL_JOYSTICK_HIDAPI".into(), "0".into(), 2),
            Startup::Override("SDL_JOYSTICK_RAWINPUT".into(), "0".into(), 2),
            Startup::Override("SDL_XINPUT_ENABLED".into(), "0".into(), 2),
            Startup::Override("SDL_JOYSTICK_DIRECTINPUT".into(), "0".into(), 2),
            Startup::Override("SDL_JOYSTICK_GAMEINPUT".into(), "0".into(), 2),
            Startup::Override("SDL_JOYSTICK_WGI".into(), "1".into(), 2),
            Startup::Override("SDL_JOYSTICK_GAMEINPUT_RAW".into(), "0".into(), 2),
            Startup::Init(SDL_INIT_GAMEPAD),
        ]));
    }

    #[test]
    fn refused_wgi_hint_does_not_silently_initialize_a_different_backend() {
        STARTUP.with_borrow_mut(Vec::clear);
        REFUSE_HINT.set(true);
        let mut api = fake_api();
        api.set_hint_priority = record_override;
        api.init = record_init;
        let result = initialize(&api, Backend::Wgi);
        REFUSE_HINT.set(false);
        assert!(result.unwrap_err().contains("cannot set SDL_JOYSTICK_HIDAPI"));
        STARTUP.with_borrow(|events| assert!(events.iter().all(|event| !matches!(event, Startup::Init(_)))));
    }

    #[test]
    fn ordinary_sdl_startup_does_not_disable_other_controller_backends() {
        STARTUP.with_borrow_mut(Vec::clear);
        REFUSE_HINT.set(true); // any attempt to force a backend would fail
        let mut api = fake_api();
        api.set_hint_priority = record_override;
        api.init = record_init;
        let result = initialize(&api, Backend::Default);
        REFUSE_HINT.set(false);
        result.unwrap();
        STARTUP.with_borrow(|events| assert_eq!(events, &[Startup::Init(SDL_INIT_GAMEPAD)]));
    }

    unsafe extern "C" fn record_quit() {
        STARTUP.with_borrow_mut(|events| events.push(Startup::Quit));
    }

    fn selection_api(results: &[bool]) -> Api {
        STARTUP.with_borrow_mut(Vec::clear);
        OUTPUT.with_borrow_mut(Vec::clear);
        REFUSE_HINT.set(false);
        GUID_SIGNATURE.set(b'g');
        INIT_RESULTS.with_borrow_mut(|queue| *queue = results.iter().copied().collect());
        let mut api = fake_api();
        api.set_hint_priority = record_override;
        api.init = record_init;
        api.quit = record_quit;
        api
    }

    fn assert_attempts(expected: &[Startup]) {
        STARTUP.with_borrow(|events| {
            let actual: Vec<_> = events.iter().filter(|e| !matches!(e, Startup::Override(..))).collect();
            assert_eq!(actual, expected.iter().collect::<Vec<_>>());
        });
    }

    #[test]
    fn gameinput_is_exclusive_and_retained_only_after_real_pad_verification() {
        let api = selection_api(&[true]);
        CONNECTED.with_borrow_mut(|ids| *ids = vec![10]);
        let selection = select_backend(&api, Backend::GameInputFirst, gameinput_candidate).unwrap();
        assert_eq!(selection.backend, Backend::GameInput);
        assert!(selection.fallback.is_none());
        assert!(selection.verified.unwrap().contains("trigger-rumble capability verified"));
        assert_attempts(&[Startup::Init(SDL_INIT_GAMEPAD)]);
        STARTUP.with_borrow(|events| {
            let overrides: Vec<_> = events.iter().filter_map(|e| match e {
                Startup::Override(name, value, priority) => Some((name.as_str(), value.as_str(), *priority)),
                _ => None,
            }).collect();
            assert_eq!(overrides, [
                ("SDL_JOYSTICK_HIDAPI", "0", 2), ("SDL_JOYSTICK_RAWINPUT", "0", 2),
                ("SDL_XINPUT_ENABLED", "0", 2), ("SDL_JOYSTICK_DIRECTINPUT", "0", 2),
                ("SDL_JOYSTICK_GAMEINPUT", "1", 2), ("SDL_JOYSTICK_WGI", "0", 2),
                ("SDL_JOYSTICK_GAMEINPUT_RAW", "0", 2),
            ]);
        });
        assert_eq!(OUTPUT.with_borrow_mut(std::mem::take), [Output::Close(10)]);
    }

    #[test]
    fn gameinput_init_failure_cleans_up_once_and_skips_device_probe_before_wgi() {
        let api = selection_api(&[false, true]);
        let selection = select_backend(&api, Backend::GameInputFirst, |_| panic!("failed SDL cannot be probed")).unwrap();
        assert_eq!(selection.backend, Backend::Wgi);
        assert!(selection.fallback.unwrap().contains("did not start"));
        assert_attempts(&[Startup::Init(SDL_INIT_GAMEPAD), Startup::Quit, Startup::Init(SDL_INIT_GAMEPAD)]);
    }

    #[test]
    fn missing_wrong_backend_and_body_only_pads_all_fall_back_after_quit() {
        for (ids, signature, expected) in [
            (vec![], b'g', "no GameInput"),
            (vec![10], b'x', "XInput instead"),
            (vec![1], b'g', "trigger_rumble=false"),
        ] {
            let api = selection_api(&[true, true]);
            CONNECTED.with_borrow_mut(|connected| *connected = ids.clone());
            GUID_SIGNATURE.set(signature);
            let selection = select_backend(&api, Backend::GameInputFirst, |api| discover_gameinput(api, Duration::ZERO)).unwrap();
            assert_eq!(selection.backend, Backend::Wgi);
            assert!(selection.fallback.unwrap().contains(expected));
            assert_attempts(&[Startup::Init(SDL_INIT_GAMEPAD), Startup::Quit, Startup::Init(SDL_INIT_GAMEPAD)]);
            assert_eq!(OUTPUT.with_borrow_mut(std::mem::take), if signature == b'g' && !ids.is_empty() { vec![Output::Close(1)] } else { vec![] });
        }
    }

    #[test]
    fn disconnected_or_unopenable_gameinput_pad_is_not_accepted() {
        unsafe extern "C" fn disconnected(_: Gamepad) -> bool { false }
        unsafe extern "C" fn cannot_open(_: u32) -> Gamepad { std::ptr::null_mut() }
        let mut api = selection_api(&[]);
        CONNECTED.with_borrow_mut(|ids| *ids = vec![10]);
        api.gamepad_connected = disconnected;
        assert!(gameinput_candidate(&api).unwrap_err().contains("connected=false"));
        assert_eq!(OUTPUT.with_borrow_mut(std::mem::take), [Output::Close(10)]);
        api.open_gamepad = cannot_open;
        assert!(gameinput_candidate(&api).unwrap_err().contains("cannot open"));
        assert!(OUTPUT.with_borrow(Vec::is_empty));
    }

    #[test]
    fn explicit_backend_diagnostics_do_not_silently_cross_fallback() {
        let api = selection_api(&[true]);
        assert!(select_backend(&api, Backend::GameInput, |_| Err("test rejection".into())).unwrap_err().contains("test rejection"));
        assert_attempts(&[Startup::Init(SDL_INIT_GAMEPAD), Startup::Quit]);
        for backend in [Backend::Wgi, Backend::Default] {
            let api = selection_api(&[true]);
            assert_eq!(select_backend(&api, backend, |_| panic!("no GI attempt requested")).unwrap().backend, backend);
            assert_attempts(&[Startup::Init(SDL_INIT_GAMEPAD)]);
        }
    }

    #[test]
    fn both_init_failures_are_reported_and_both_attempts_cleaned_up() {
        let api = selection_api(&[false, false]);
        let error = select_backend(&api, Backend::GameInputFirst, |_| unreachable!()).unwrap_err();
        assert!(error.contains("GameInput:") && error.contains("WGI fallback:"));
        assert_attempts(&[Startup::Init(SDL_INIT_GAMEPAD), Startup::Quit, Startup::Init(SDL_INIT_GAMEPAD), Startup::Quit]);
    }

    #[test]
    fn known_legacy_sdl_reports_build_problem_and_goes_directly_to_wgi() {
        let mut api = selection_api(&[true]);
        api.build_support = build_support::Support::Legacy;
        let selected = select_backend(&api, Backend::GameInputFirst, |_| panic!("known unsupported build cannot probe GameInput")).unwrap();
        assert_eq!(selected.backend, Backend::Wgi);
        assert!(selected.fallback.unwrap().contains("legacy GameInput SDK headers"));
        assert_attempts(&[Startup::Init(SDL_INIT_GAMEPAD)]);
        let api = selection_api(&[]);
        let api = Api { build_support: build_support::Support::Legacy, ..api };
        assert!(select_backend(&api, Backend::GameInput, |_| unreachable!()).unwrap_err().contains("legacy GameInput SDK headers"));
        assert_attempts(&[]);
    }


    #[test]
    fn trigger_capability_and_motor_output_follow_hotplug_and_shutdown() {
        let api = fake_api();
        let shared = Shared {
            pads: Mutex::new([None; PADS]),
            rumble: Mutex::new([None; PADS]),
        };
        let effects = Mutex::new(xbox_triggers::Effects::default());
        lock(&effects).set_enabled(true);
        let mut thread = Thread {
            api,
            shared: &shared,
            effects: Some(&effects),
            pads: [const { None }; PADS],
            changes: [0; PADS],
            refused: Vec::new(),
            rumble_refused: false,
        };
        let devices: [Device; DEVICES] = std::array::from_fn(|slot| Device::new(slot, false));
        let motors = || {
            let slot = lock(&effects).slot();
            devices
                .each_ref()
                .map(|device| device.info_for_trigger_slot(slot).rumble_motors)
        };
        let query = |slot: usize| {
            let mut effects = lock(&effects);
            let info = devices[slot].info_for_trigger_slot(effects.slot());
            (effects.first_info_query(slot), info.rumble_motors)
        };
        let tick = |thread: &mut Thread<'_>, ids: &[u32]| {
            CONNECTED.with_borrow_mut(|connected| {
                connected.clear();
                connected.extend_from_slice(ids);
            });
            thread.tick();
            OUTPUT.with_borrow_mut(std::mem::take)
        };
        let activate = |id| {
            let mut effects = lock(&effects);
            let effect = Trigger::Vibration {
                position: 0,
                amplitude: 8,
                frequency: 30,
            };
            effects.capture(id, 0, effect, false);
            effects.capture(id, 1, effect, false);
        };
        let body_only = [3, 3, 3, 3, 0, 0];

        assert!(tick(&mut thread, &[]).is_empty());
        assert_eq!(motors(), body_only);
        let cached = devices[1].info_for_trigger_slot(lock(&effects).slot());
        assert_eq!(query(1), (Some(0), 3));
        assert!(tick(&mut thread, &[1]).is_empty());
        assert_eq!(motors(), body_only);
        assert_eq!(query(0), (Some(1), 3));
        assert!(tick(&mut thread, &[1, 10]).is_empty());
        assert_eq!(motors(), body_only);
        assert_eq!(query(1), (Some(2), 3));

        assert_eq!(tick(&mut thread, &[10]), [Output::Close(1)]);
        assert!(lock(&shared.pads)[1].is_some());
        assert_eq!(motors(), [3, 0xF, 3, 3, 0, 0]);
        assert_eq!(query(1), (Some(3), 0xF));
        assert_eq!(cached.rumble_motors, 3);
        let active = |id| Output::Triggers(id, u16::MAX, u16::MAX, TRIGGER_RUMBLE_HOLD_MS);
        let stopped = |id| Output::Triggers(id, 0, 0, 0);
        activate(10);
        assert_eq!(tick(&mut thread, &[10]), [active(10)]);
        assert_eq!(query(1), (None, 0xF));

        assert_eq!(tick(&mut thread, &[10, 11]), [stopped(10)]);
        assert_eq!(motors(), body_only);
        assert_eq!(query(1), (Some(4), 3));
        assert_eq!(tick(&mut thread, &[10]), [Output::Close(11)]);
        assert_eq!(motors(), [3, 0xF, 3, 3, 0, 0]);
        assert_eq!(query(1), (Some(5), 0xF));
        activate(10);
        assert_eq!(tick(&mut thread, &[10]), [active(10)]);
        assert_eq!(tick(&mut thread, &[]), [stopped(10), Output::Close(10)]);
        assert_eq!(motors(), body_only);
        assert_eq!(query(1), (Some(6), 3));

        assert!(tick(&mut thread, &[12]).is_empty());
        assert_eq!(motors(), [0xF, 3, 3, 3, 0, 0]);
        assert_eq!(query(0), (Some(7), 0xF));
        activate(12);
        assert_eq!(tick(&mut thread, &[12]), [active(12)]);
        thread.stop();
        assert_eq!(
            OUTPUT.with_borrow_mut(std::mem::take),
            [stopped(12), Output::Close(12), Output::Quit]
        );
        assert_eq!(motors(), body_only);
        assert_eq!(query(0), (Some(8), 3));
        assert!(lock(&shared.pads).iter().all(Option::is_none));
    }

    #[test]
    fn failed_trigger_writes_retry_without_losing_stops_or_blocking_new_levels() {
        let api = fake_api();
        let make_pad = || Pad {
            id: 10, gamepad: std::ptr::without_provenance_mut(10), name: "test".into(), input: LastInput::Pad,
            raw: Raw::default(), rumble: None, trigger_support: Some(true),
            trigger_rumble: None, trigger_rumble_refused: false, trigger_retry: None,
        };
        let take = || OUTPUT.with_borrow_mut(std::mem::take);
        take();
        TRIGGER_RESULTS.with_borrow_mut(|results| { results.clear(); results.extend([true, false, true]); });
        let mut pad = make_pad();
        pad.rumble_triggers(&api, [1234, 5678]);
        pad.rumble_triggers(&api, [0; 2]); // stop fails; last accepted motors remain active
        assert_eq!(pad.trigger_rumble.map(|v| v.0), Some([1234, 5678]));
        assert_eq!(take().len(), 2);
        pad.rumble_triggers(&api, [0; 2]); // same failed request is rate limited
        assert!(take().is_empty());
        pad.trigger_retry.as_mut().unwrap().1 = Instant::now() - TRIGGER_RUMBLE_RETRY;
        pad.rumble_triggers(&api, [0; 2]);
        assert_eq!(take(), [Output::Triggers(10, 0, 0, 0)]);
        assert!(pad.trigger_rumble.is_none() && pad.trigger_retry.is_none());

        TRIGGER_RESULTS.with_borrow_mut(|results| results.extend([false, true]));
        pad.rumble_triggers(&api, [100, 200]); // a failed start is not accepted/cached
        assert!(pad.trigger_rumble.is_none());
        pad.rumble_triggers(&api, [300, 400]); // changed levels bypass retry delay
        assert_eq!(take().len(), 2);
        assert_eq!(pad.trigger_rumble.map(|v| v.0), Some([300, 400]));
        assert!(pad.trigger_retry.is_none());

        TRIGGER_RESULTS.with_borrow_mut(|results| results.extend([false, true]));
        pad.rumble_triggers(&api, [0; 2]);
        pad.close(&api); // final stop bypasses rate limit, then closes
        assert_eq!(take(), [Output::Triggers(10, 0, 0, 0), Output::Triggers(10, 0, 0, 0), Output::Close(10)]);

        TRIGGER_RESULTS.with_borrow_mut(|results| results.extend([false, true]));
        let mut pad = make_pad();
        pad.rumble_triggers(&api, [100, 200]);
        pad.rumble_triggers(&api, [0; 2]); // explicit stop after a failed start is still sent
        assert_eq!(take(), [Output::Triggers(10, 100, 200, TRIGGER_RUMBLE_HOLD_MS), Output::Triggers(10, 0, 0, 0)]);
        assert!(pad.trigger_rumble.is_none() && pad.trigger_retry.is_none());
        TRIGGER_RESULTS.with_borrow(|results| assert!(results.is_empty()));
    }

    #[test]
    fn touchpad_click_and_back_both_map_to_view() {
        const SDL_GAMEPAD_BUTTON_BACK: c_int = 4;
        const SDL_GAMEPAD_BUTTON_TOUCHPAD: c_int = 20;

        assert_eq!(buttons_from(|b| b == SDL_GAMEPAD_BUTTON_TOUCHPAD), VIEW);
        assert_eq!(buttons_from(|b| b == SDL_GAMEPAD_BUTTON_BACK), VIEW);
        assert_eq!(
            buttons_from(|b| b == SDL_GAMEPAD_BUTTON_TOUCHPAD || b == SDL_GAMEPAD_BUTTON_BACK),
            VIEW
        );

        let raw = Raw {
            buttons: buttons_from(|b| b == SDL_GAMEPAD_BUTTON_TOUCHPAD),
            axes: [0; AXES],
        };
        assert_eq!(raw.state().buttons, VIEW);
        // XINPUT_GAMEPAD_BACK (0x0020) is reflected in edge-line `down()`.
        assert_eq!(raw.down(), 0x0020);
    }

    #[test]
    fn unmapped_sdl_buttons_do_not_leak_bits() {
        // Guide (5), Misc1 (15), Paddles (16..=19), Misc2+ (21..=25).
        assert_eq!(buttons_from(|b| matches!(b, 5 | 15..=19 | 21..=25)), 0);
        assert_eq!(buttons_from(|b| b == 0 || b == 6 || b == 20), A | MENU | VIEW);
    }

    #[test]
    fn nintendo_prompts_accept_switch_pro_and_paired_joycons_only() {
        for kind in [7, 10] {
            assert_eq!(input_kind(kind), LastInput::NintendoPad);
        }
        // Individual Joy-Cons (8/9) and GameCube (11) have different layouts.
        for kind in [-1, 0, 1, 2, 3, 4, 5, 6, 8, 9, 11, 12, 255, c_int::MAX] {
            assert_eq!(input_kind(kind), LastInput::Pad, "SDL type {kind}");
        }
    }


    #[test]
    fn nintendo_identity_follows_hotplug_state_changes_and_slot_reuse() {
        use std::cell::{Cell, RefCell};
        thread_local! {
            static CONNECTED: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
            static LEFT_X: Cell<i16> = const { Cell::new(0) };
        }
        unsafe extern "C" fn gamepads(count: *mut c_int) -> *mut u32 {
            CONNECTED.with_borrow_mut(|ids| {
                // SAFETY: the wrapper passes valid space for the count.
                unsafe { *count = ids.len() as c_int };
                ids.as_mut_ptr()
            })
        }
        unsafe extern "C" fn open(id: u32) -> Gamepad {
            // Fake handles are IDs; no stub dereferences them.
            std::ptr::without_provenance_mut(id as usize)
        }
        unsafe extern "C" fn connected(pad: Gamepad) -> bool {
            CONNECTED.with_borrow(|ids| ids.contains(&(pad.addr() as u32)))
        }
        unsafe extern "C" fn gamepad_type(pad: Gamepad) -> c_int {
            match pad.addr() { 20 => 7, 23 => 10, 21 => 3, _ => 0 }
        }
        unsafe extern "C" fn button(_: Gamepad, button: c_int) -> bool { button == 0 }
        unsafe extern "C" fn axis(_: Gamepad, axis: c_int) -> i16 {
            if axis == 0 { LEFT_X.get() } else { 0 }
        }
        let api = Api {
            get_gamepads: gamepads, open_gamepad: open,
            gamepad_connected: connected, get_gamepad_type: gamepad_type,
            get_gamepad_button: button, get_gamepad_axis: axis,
            ..fake_api()
        };
        let shared = Shared { pads: Mutex::new([None; PADS]), rumble: Mutex::new([None; PADS]) };
        let mut thread = Thread {
            api, shared: &shared, effects: None, pads: [const { None }; PADS], changes: [0; PADS],
            refused: Vec::new(), rumble_refused: false,
        };
        let connect = |ids: &[u32]| CONNECTED.with_borrow_mut(|v| *v = ids.to_vec());
        connect(&[20, 21]); // Switch Pro alongside Xbox
        thread.tick();
        let first = *lock(&shared.pads);
        assert_eq!(first[0].unwrap().input, LastInput::NintendoPad);
        assert_eq!(first[1].unwrap().input, LastInput::Pad);
        assert_eq!(first[0].unwrap().state.buttons, A, "south keeps its positional binding");
        connect(&[21]);
        thread.tick();
        assert!(lock(&shared.pads)[0].is_none());
        connect(&[23, 21]); // combined Joy-Con pair reuses the vacant slot
        thread.tick();
        let paired = *lock(&shared.pads);
        assert_eq!(paired[0].unwrap().input, LastInput::NintendoPad);
        assert_eq!(paired[0].unwrap().state.buttons, A);
        assert_eq!(paired[1].unwrap().input, LastInput::Pad);
        LEFT_X.set(16_000);
        thread.tick(); // a changed state keeps the identity in the next snapshot
        let moved = lock(&shared.pads)[0].unwrap();
        assert!(moved.state.left_x > 0.4);
        assert_eq!(moved.input, LastInput::NintendoPad);
        assert!(moved.changes > paired[0].unwrap().changes);
        connect(&[21]);
        thread.tick();
        assert!(lock(&shared.pads)[0].is_none());
        connect(&[22]); // unknown replacement must not inherit Nintendo prompts
        thread.tick();
        assert_eq!(lock(&shared.pads)[0].unwrap().input, LastInput::Pad);
        assert!(lock(&shared.pads)[1].is_none());
        thread.stop();
    }
}
