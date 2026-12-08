//! Build-time capability is distinct from the installed Windows runtime.
use super::*;

// Fingerprint of the legacy SDK DLL inherited from the original runtime ZIP.
const LEGACY_BLAKE3: &str = "8859256e8116b61c22a8f3d3e841835bd3c7657bec9bb1eb619c97aec92c858f";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Support {
    Modern(u32),
    Legacy,
    Unknown,
}

impl Support {
    pub(super) fn classify(sdk: Option<u32>, fingerprint: Option<&str>) -> Self {
        match sdk {
            Some(0) => Self::Legacy,
            Some(version) => Self::Modern(version),
            None if fingerprint == Some(LEGACY_BLAKE3) => Self::Legacy,
            None => Self::Unknown,
        }
    }

    pub(super) fn unsupported_reason(self) -> Option<&'static str> {
        (self == Self::Legacy).then_some("SDL3.dll was built with legacy GameInput SDK headers and cannot initialize desktop GameInput. Use the verified modern-SDK SDL build from tools/sdl/build-sdl.py; WGI remains available")
    }
}

pub(super) fn inspect(
    module: windows_sys::Win32::Foundation::HMODULE,
    path: &std::path::Path,
) -> Support {
    // This optional export is supplied by our source builder. An unmarked
    // third-party DLL is unknown, not automatically unsupported: actual pad
    // verification remains decisive. Reading this marker initializes no input.
    let marker = unsafe { GetProcAddress(module, c"LARP_SDL_GameInputSDKVersion".as_ptr().cast()) };
    let sdk = marker.map(|function| {
        // SAFETY: the builder's exported C ABI: unsigned int f(void).
        let function: unsafe extern "C" fn() -> u32 = unsafe { std::mem::transmute(function) };
        unsafe { function() }
    });
    let fingerprint = if sdk.is_none() {
        std::fs::read(path)
            .ok()
            .map(|bytes| blake3::hash(&bytes).to_hex().to_string())
    } else {
        None
    };
    let support = Support::classify(sdk, fingerprint.as_deref());
    tracing::info!(?support, sdk_api = ?sdk, path = %path.display(), "host pads: SDL GameInput build capability");
    if let Some(reason) = support.unsupported_reason() {
        tracing::warn!("host pads: {reason}");
    }
    support
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_metadata_is_unknown_and_only_known_legacy_builds_are_rejected() {
        assert_eq!(Support::classify(None, None), Support::Unknown);
        assert_eq!(
            Support::classify(None, Some("another DLL")),
            Support::Unknown
        );
        assert_eq!(
            Support::classify(None, Some(LEGACY_BLAKE3)),
            Support::Legacy
        );
        assert_eq!(Support::classify(Some(0), None), Support::Legacy);
        assert_eq!(Support::classify(Some(3), None), Support::Modern(3));
        assert!(Support::Unknown.unsupported_reason().is_none());
        assert!(Support::Modern(3).unsupported_reason().is_none());
        assert!(
            Support::Legacy
                .unsupported_reason()
                .unwrap()
                .contains("legacy GameInput SDK headers")
        );
    }
}
