//! Own each MMCSS registration on the thread that created it. Pacer
//! guesses are conservative by default and have a recoverable quota.
use std::cell::RefCell;
use std::marker::PhantomData;
use std::rc::Rc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pacers {
    Off,
    Named,
    Heuristic,
}

fn pacer_policy(value: Option<&str>) -> Pacers {
    match value.map(str::trim) {
        Some("0") => Pacers::Off,
        Some("1") => Pacers::Heuristic,
        _ => Pacers::Named,
    }
}

pub(super) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_SOUND_THREADS").map_or(true, |v| v.trim() != "0"))
}

pub(super) fn decoder_class(explicit: Option<i32>, on: bool) -> bool {
    explicit.is_none() && on
}

fn audio_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    ["audio", "sound", "mixer", "fmod"]
        .iter()
        .any(|part| name.contains(part))
}

fn eligible(policy: Pacers, name: &str, busy: Option<u64>) -> bool {
    busy.is_some_and(|n| n < 30)
        && match policy {
            Pacers::Off => false,
            Pacers::Named => audio_name(name),
            Pacers::Heuristic => true,
        }
}

struct Slots {
    used: AtomicU32,
    limit: u32,
}
impl Slots {
    const fn new(limit: u32) -> Self {
        Self {
            used: AtomicU32::new(0),
            limit,
        }
    }
    fn take(&self) -> Option<Permit<'_>> {
        self.used
            .fetch_update(Relaxed, Relaxed, |n| {
                if n < self.limit { Some(n + 1) } else { None }
            })
            .ok()
            .map(|_| Permit(self))
    }
}
struct Permit<'a>(&'a Slots);
impl Drop for Permit<'_> {
    fn drop(&mut self) {
        self.0.used.fetch_sub(1, Relaxed);
    }
}
static PACERS: Slots = Slots::new(3);

trait Backend {
    type Handle;
    fn register(&self) -> Result<Self::Handle, u32>;
    fn priority(&self, task: &Self::Handle) -> Result<(), u32>;
    fn revert(&self, task: &Self::Handle);
}

struct Registration<'a, B: Backend> {
    backend: B,
    task: B::Handle,
    permit: Option<Permit<'a>>,
    priority_error: Option<u32>,
    // AvRevertMmThreadCharacteristics must execute on the creating thread.
    _owner_thread: PhantomData<Rc<()>>,
}
impl<'a, B: Backend> Registration<'a, B> {
    fn new(backend: B, permit: Option<Permit<'a>>) -> Result<Self, u32> {
        let task = backend.register()?; // failure drops/returns the permit
        let priority_error = backend.priority(&task).err();
        Ok(Self {
            backend,
            task,
            permit,
            priority_error,
            _owner_thread: PhantomData,
        })
    }
}
impl<B: Backend> Drop for Registration<'_, B> {
    fn drop(&mut self) {
        self.backend.revert(&self.task);
    }
}

struct State<'a, B: Backend> {
    registration: Option<Registration<'a, B>>,
    retry: Option<Instant>,
    direct: bool,
    candidate_reported: bool,
}
impl<'a, B: Backend> State<'a, B> {
    const fn new() -> Self {
        Self {
            registration: None,
            retry: None,
            direct: false,
            candidate_reported: false,
        }
    }
    fn register(&mut self, backend: B, permit: Option<Permit<'a>>) -> Result<bool, u32> {
        if let Some(registration) = &mut self.registration {
            // A proven audio thread need not occupy a guessed-pacer slot.
            if permit.is_none() {
                registration.permit.take();
            }
            return Ok(false);
        }
        self.registration = Some(Registration::new(backend, permit)?);
        Ok(true)
    }
}

struct Platform;
impl Backend for Platform {
    #[cfg(windows)]
    type Handle = windows_sys::Win32::Foundation::HANDLE;
    #[cfg(not(windows))]
    type Handle = ();
    fn register(&self) -> Result<Self::Handle, u32> {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Threading::AvSetMmThreadCharacteristicsW;
            let mut index = 0;
            // SAFETY: static nul-terminated name and a valid output.
            let task = unsafe {
                AvSetMmThreadCharacteristicsW(windows_sys::core::w!("Pro Audio"), &mut index)
            };
            if task.is_null() {
                Err(unsafe { windows_sys::Win32::Foundation::GetLastError() })
            } else {
                Ok(task)
            }
        }
        #[cfg(not(windows))]
        {
            Err(50)
        }
    }
    fn priority(&self, task: &Self::Handle) -> Result<(), u32> {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Threading::{
                AVRT_PRIORITY_HIGH, AvSetMmThreadPriority,
            };
            // SAFETY: a live MMCSS task owned by this thread. This changes
            // priority within its task, never raw TIME_CRITICAL priority.
            if unsafe { AvSetMmThreadPriority(*task, AVRT_PRIORITY_HIGH) } != 0 {
                Ok(())
            } else {
                Err(unsafe { windows_sys::Win32::Foundation::GetLastError() })
            }
        }
        #[cfg(not(windows))]
        {
            let _ = task;
            Ok(())
        }
    }
    fn revert(&self, task: &Self::Handle) {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Threading::AvRevertMmThreadCharacteristics;
            // SAFETY: the !Send registration is in this thread's TLS.
            if unsafe { AvRevertMmThreadCharacteristics(*task) } == 0 {
                tracing::warn!(
                    error = unsafe { windows_sys::Win32::Foundation::GetLastError() },
                    "sound scheduling: MMCSS task cleanup failed"
                );
            }
        }
        #[cfg(not(windows))]
        {
            let _ = task;
        }
    }
}

thread_local! {
    static SOUND: RefCell<State<'static, Platform>> = const { RefCell::new(State::new()) };
    static PROBE: RefCell<Probe> = const { RefCell::new(Probe::new()) };
}

/// Explicit audio activity, not activation/setup or arbitrary API calls.
pub(crate) fn seen(role: &'static str) -> bool {
    if !enabled() {
        return false;
    }
    SOUND.with(|cell| {
        let mut state = cell.borrow_mut();
        if !state.direct {
            state.retry = None;
            state.direct = true;
        }
        install(&mut state, None, role)
    })
}

fn install(
    state: &mut State<'static, Platform>,
    permit: Option<Permit<'static>>,
    role: &'static str,
) -> bool {
    if state.registration.is_none() && state.retry.is_some_and(|until| Instant::now() < until) {
        return false;
    }
    match state.register(Platform, permit) {
        Ok(fresh) => {
            if fresh {
                let priority_error = state.registration.as_ref().and_then(|r| r.priority_error);
                tracing::info!(role, thread = ?std::thread::current().id(), ?priority_error,
                    "sound scheduling: registered in Pro Audio (MMCSS)");
            }
            true
        }
        Err(error) => {
            state.retry = Some(Instant::now() + Duration::from_secs(5));
            tracing::warn!(
                role,
                error,
                "sound scheduling: MMCSS unavailable; retaining ordinary priority"
            );
            false
        }
    }
}

fn cpu_ticks() -> Option<u64> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut made, mut ended, mut kernel, mut user) = (zero, zero, zero, zero);
        // SAFETY: current thread and correctly sized output structures.
        if unsafe {
            GetThreadTimes(
                GetCurrentThread(),
                &mut made,
                &mut ended,
                &mut kernel,
                &mut user,
            )
        } == 0
        {
            return None;
        }
        let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
        Some(ticks(kernel) + ticks(user))
    }
    #[cfg(not(windows))]
    {
        None
    }
}

fn thread_name() -> String {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadDescription};
        let mut text = std::ptr::null_mut();
        // SAFETY: current thread and a valid output. Windows allocates the
        // string; it is always released after reading it.
        if unsafe { GetThreadDescription(GetCurrentThread(), &mut text) } < 0 || text.is_null() {
            return String::new();
        }
        let mut n = 0;
        unsafe {
            while n < 256 && *text.add(n) != 0 {
                n += 1;
            }
            let name = String::from_utf16_lossy(std::slice::from_raw_parts(text, n));
            LocalFree(text.cast());
            name
        }
    }
    #[cfg(not(windows))]
    {
        std::thread::current().name().unwrap_or("").to_owned()
    }
}

struct Probe {
    count: u32,
    start: Option<(u64, Instant)>,
    next: Option<Instant>,
}
impl Probe {
    const fn new() -> Self {
        Self {
            count: 0,
            start: None,
            next: None,
        }
    }
    fn observe(&mut self, ms: u32, now: Instant, cpu: impl FnOnce() -> Option<u64>) -> Option<u64> {
        if !(1..=2).contains(&ms) || self.next.is_some_and(|next| now < next) {
            return None;
        }
        self.count += 1;
        if self.count == 100 {
            self.start = cpu().map(|ticks| (ticks, now));
            return None;
        }
        if self.count != 600 {
            return None;
        }
        self.count = 0;
        self.next = Some(now + Duration::from_secs(5));
        let (start_cpu, at) = self.start.take()?;
        let used = cpu()?.checked_sub(start_cpu)?;
        let wall = now.saturating_duration_since(at).as_nanos() / 100;
        if wall == 0 {
            return None;
        }
        Some(((u128::from(used) * 100 / wall).min(u128::from(u64::MAX))) as u64)
    }
}

pub(crate) fn sleep(ms: u32) {
    if !(1..=2).contains(&ms) || !enabled() {
        return;
    }
    static POLICY: OnceLock<Pacers> = OnceLock::new();
    let policy =
        *POLICY.get_or_init(|| pacer_policy(std::env::var("LARP_SOUND_PACERS").ok().as_deref()));
    if policy == Pacers::Off {
        return;
    }
    if SOUND.with(|cell| cell.borrow().registration.is_some()) {
        return;
    }
    let busy = PROBE.with(|probe| probe.borrow_mut().observe(ms, Instant::now(), cpu_ticks));
    let Some(busy) = busy else {
        return;
    };
    if busy >= 30 {
        return;
    }
    let name = thread_name();
    if !eligible(policy, &name, Some(busy)) {
        SOUND.with(|cell| {
            let mut state = cell.borrow_mut();
            if !state.candidate_reported {
                state.candidate_reported = true;
                tracing::info!(name, busy_percent = busy,
                    "sound scheduling: unnamed/non-audio pacer candidate left unchanged (LARP_SOUND_PACERS=1 opts in)");
            }
        });
        return;
    }
    SOUND.with(|cell| {
        if let Some(permit) = PACERS.take() {
            install(&mut cell.borrow_mut(), Some(permit), "audio pacing thread");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, atomic::AtomicUsize};
    #[derive(Default)]
    struct Calls {
        attempts: AtomicUsize,
        priority: AtomicUsize,
        reverted: AtomicUsize,
    }
    struct Fake {
        calls: Arc<Calls>,
        fail_register: bool,
        fail_priority: bool,
    }
    impl Backend for Fake {
        type Handle = std::thread::ThreadId;
        fn register(&self) -> Result<Self::Handle, u32> {
            self.calls.attempts.fetch_add(1, Relaxed);
            if self.fail_register {
                Err(5)
            } else {
                Ok(std::thread::current().id())
            }
        }
        fn priority(&self, task: &Self::Handle) -> Result<(), u32> {
            assert_eq!(*task, std::thread::current().id());
            self.calls.priority.fetch_add(1, Relaxed);
            if self.fail_priority { Err(6) } else { Ok(()) }
        }
        fn revert(&self, task: &Self::Handle) {
            assert_eq!(*task, std::thread::current().id());
            self.calls.reverted.fetch_add(1, Relaxed);
        }
    }
    fn fake(calls: &Arc<Calls>) -> Fake {
        Fake {
            calls: calls.clone(),
            fail_register: false,
            fail_priority: false,
        }
    }

    #[test]
    fn registration_failure_returns_quota_and_does_not_raise_priority() {
        let slots = Slots::new(1);
        let calls = Arc::new(Calls::default());
        let failed = Fake {
            fail_register: true,
            ..fake(&calls)
        };
        assert!(Registration::new(failed, slots.take()).is_err());
        assert_eq!(slots.used.load(Relaxed), 0);
        assert_eq!(calls.priority.load(Relaxed), 0);
        assert_eq!(calls.reverted.load(Relaxed), 0);
        let guard = Registration::new(fake(&calls), slots.take()).unwrap();
        assert_eq!(slots.used.load(Relaxed), 1);
        drop(guard);
        assert_eq!(slots.used.load(Relaxed), 0);
        assert_eq!(calls.reverted.load(Relaxed), 1);
    }
    #[test]
    fn direct_and_pacer_activity_share_one_registration() {
        let slots = Slots::new(1);
        let calls = Arc::new(Calls::default());
        let mut state = State::new();
        assert!(state.register(fake(&calls), slots.take()).unwrap());
        assert!(!state.register(fake(&calls), None).unwrap());
        assert_eq!(slots.used.load(Relaxed), 0);
        assert_eq!(calls.attempts.load(Relaxed), 1);
        drop(state);
        assert_eq!(calls.reverted.load(Relaxed), 1);
    }
    #[test]
    fn failed_mmcss_priority_hint_still_releases_registered_task() {
        let calls = Arc::new(Calls::default());
        let guard = Registration::new(
            Fake {
                fail_priority: true,
                ..fake(&calls)
            },
            None,
        )
        .unwrap();
        assert_eq!(guard.priority_error, Some(6));
        drop(guard);
        assert_eq!(calls.reverted.load(Relaxed), 1);
    }
    #[test]
    fn thread_exit_releases_task_and_pacer_permit_on_owner_thread() {
        static SLOTS: Slots = Slots::new(1);
        thread_local! { static TASK: RefCell<Option<Registration<'static, Fake>>> = const { RefCell::new(None) }; }
        let calls = Arc::new(Calls::default());
        let child = calls.clone();
        std::thread::spawn(move || {
            TASK.with(|t| {
                *t.borrow_mut() = Some(Registration::new(fake(&child), SLOTS.take()).unwrap())
            })
        })
        .join()
        .unwrap();
        assert_eq!(SLOTS.used.load(Relaxed), 0);
        assert_eq!(calls.reverted.load(Relaxed), 1);
    }
    #[test]
    fn quota_is_bounded_under_concurrent_pacer_churn() {
        let slots = Slots::new(3);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    for _ in 0..1000 {
                        if let Some(_permit) = slots.take() {
                            assert!(slots.used.load(Relaxed) <= 3);
                            std::thread::yield_now();
                        }
                    }
                });
            }
        });
        assert_eq!(slots.used.load(Relaxed), 0);
    }
    #[test]
    fn policies_preserve_explicit_decoder_priority_and_reject_unidentified_pacers() {
        assert!(decoder_class(None, true));
        assert!(!decoder_class(None, false));
        for n in -2..=2 {
            assert!(!decoder_class(Some(n), true));
        }
        assert_eq!(pacer_policy(None), Pacers::Named);
        assert!(eligible(Pacers::Named, "FMOD Audio Timer", Some(1)));
        assert!(!eligible(Pacers::Named, "render worker", Some(1)));
        assert!(!eligible(Pacers::Named, "audio mixer", None));
        assert!(!eligible(Pacers::Named, "audio mixer", Some(30)));
        assert!(eligible(Pacers::Heuristic, "", Some(1)));
        assert!(!eligible(Pacers::Off, "audio", Some(1)));
    }
    #[test]
    fn probe_excludes_zero_sleeps_and_failed_cpu_measurements_and_can_retry() {
        let mut probe = Probe::new();
        let start = Instant::now();
        for _ in 0..1000 {
            assert!(
                probe
                    .observe(0, start, || panic!("CPU probe on Sleep(0)"))
                    .is_none()
            );
        }
        assert_eq!(probe.count, 0);
        for i in 1..=600 {
            assert!(
                probe
                    .observe(1, start + Duration::from_millis(i), || None)
                    .is_none()
            );
        }
        let mut answer = None;
        for i in 1..=600 {
            answer = probe.observe(
                1,
                start + Duration::from_secs(7) + Duration::from_millis(i),
                || Some(i * 100),
            );
        }
        assert_eq!(answer, Some(1));
    }
}
