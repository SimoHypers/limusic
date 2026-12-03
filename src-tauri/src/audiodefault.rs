//! The OS's default output device, as the mpv name `audio-device-list` lists it. Settings ▸ General ▸
//! System shows it beside "System default", because "default" is the one row whose answer depends on
//! what the OS is routing to, and mpv will not say which device that is: `audio-device` reads back
//! the literal `auto` it was set to, and the `audio-out-detected-device` property older builds
//! carried is gone from libmpv 0.42.
//!
//! Every platform answers with `None` when it cannot, and the row then reads "System default" plain
//! rather than naming the wrong device.

/// The default output's mpv name (`coreaudio/…`, `wasapi/…`, `pulse/…`), or `None`.
///
/// Called when the device list is read — startup, a device event, the picker opening — so the
/// per-platform query underneath is never on a hot path.
pub fn default_output() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        macos::default_output()
    }
    #[cfg(target_os = "windows")]
    {
        windows::default_output()
    }
    #[cfg(target_os = "linux")]
    {
        linux::default_output()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        None
    }
}

/// macOS: CoreAudio's default output device, by UID. mpv's coreaudio AO names its devices
/// `coreaudio/<UID>` — the built-in speakers answer `BuiltInSpeakerDevice` from both sides — so the
/// UID is the whole mapping.
#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::c_void;

    type OsStatus = i32;
    type AudioObjectId = u32;

    /// `kAudioObjectSystemObject`.
    const SYSTEM_OBJECT: AudioObjectId = 1;
    /// Four-char codes, from CoreAudio's own headers: the constants are macros there, and the
    /// framework does not export all of them as data symbols.
    const PROP_DEFAULT_OUTPUT: u32 = fourcc(*b"dOut");
    const PROP_DEVICE_UID: u32 = fourcc(*b"uid ");
    const SCOPE_GLOBAL: u32 = fourcc(*b"glob");
    /// `kAudioObjectPropertyElementMain`.
    const ELEMENT_MAIN: u32 = 0;
    /// `kCFStringEncodingUTF8`.
    const UTF8: u32 = 0x0800_0100;

    const fn fourcc(code: [u8; 4]) -> u32 {
        u32::from_be_bytes(code)
    }

    #[repr(C)]
    struct PropertyAddress {
        selector: u32,
        scope: u32,
        element: u32,
    }

    #[link(name = "CoreAudio", kind = "framework")]
    extern "C" {
        fn AudioObjectGetPropertyData(
            object: AudioObjectId,
            address: *const PropertyAddress,
            qualifier_size: u32,
            qualifier: *const c_void,
            data_size: *mut u32,
            data: *mut c_void,
        ) -> OsStatus;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFStringGetLength(s: *const c_void) -> isize;
        fn CFStringGetMaximumSizeForEncoding(length: isize, encoding: u32) -> isize;
        fn CFStringGetCString(
            s: *const c_void,
            buffer: *mut i8,
            size: isize,
            encoding: u32,
        ) -> bool;
        fn CFRelease(cf: *const c_void);
    }

    fn address(selector: u32) -> PropertyAddress {
        PropertyAddress { selector, scope: SCOPE_GLOBAL, element: ELEMENT_MAIN }
    }

    pub fn default_output() -> Option<String> {
        // SAFETY: each query passes the property address CoreAudio documents for it, and writes into
        // a buffer whose size is exactly what `data_size` says. The UID it hands back is a +1
        // CFString, released once copied.
        unsafe {
            let mut device: AudioObjectId = 0;
            let mut size = std::mem::size_of::<AudioObjectId>() as u32;
            let addr = address(PROP_DEFAULT_OUTPUT);
            let status = AudioObjectGetPropertyData(
                SYSTEM_OBJECT,
                &addr,
                0,
                std::ptr::null(),
                &mut size,
                &mut device as *mut _ as *mut c_void,
            );
            if status != 0 || device == 0 {
                return None;
            }

            let mut uid: *const c_void = std::ptr::null();
            let mut size = std::mem::size_of::<*const c_void>() as u32;
            let addr = address(PROP_DEVICE_UID);
            if AudioObjectGetPropertyData(
                device,
                &addr,
                0,
                std::ptr::null(),
                &mut size,
                &mut uid as *mut _ as *mut c_void,
            ) != 0
                || uid.is_null()
            {
                eprintln!("DBG stage2 uid_null={}", uid.is_null());
                return None;
            }

            let text = string_from(uid);
            CFRelease(uid);
            text.map(|uid| format!("coreaudio/{uid}"))
        }
    }

    /// A live `CFString` as UTF-8. SAFETY: `s` is a `CFString` the caller holds a reference to.
    unsafe fn string_from(s: *const c_void) -> Option<String> {
        let longest = CFStringGetMaximumSizeForEncoding(CFStringGetLength(s), UTF8);
        if longest <= 0 {
            return None;
        }
        let mut buf = vec![0i8; longest as usize + 1];
        if !CFStringGetCString(s, buf.as_mut_ptr(), buf.len() as isize, UTF8) {
            return None;
        }
        std::ffi::CStr::from_ptr(buf.as_ptr()).to_str().ok().map(str::to_owned)
    }
}

/// Windows: the default render endpoint's id, which mpv's wasapi AO names `wasapi/<id>`.
#[cfg(target_os = "windows")]
mod windows {
    use windows::Win32::Media::Audio::{
        eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
    };

    pub fn default_output() -> Option<String> {
        // SAFETY: every call is checked, and COM objects are released when they drop at the end of
        // the scope. A thread that already initialised COM returns an error here, which is why the
        // result is ignored rather than awaited.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
            let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
            let id = device.GetId().ok()?.to_string().ok()?;
            Some(format!("wasapi/{}", id.to_ascii_lowercase()))
        }
    }
}

/// Linux: PulseAudio (or PipeWire's pulse server) knows the default sink, and mpv's pulse AO names
/// its devices `pulse/<sink name>`.
#[cfg(target_os = "linux")]
mod linux {
    use std::process::Command;

    pub fn default_output() -> Option<String> {
        let out = Command::new("pactl").arg("get-default-sink").output().ok()?;
        if !out.status.success() {
            return None;
        }
        let sink = String::from_utf8(out.stdout).ok()?;
        let sink = sink.trim();
        (!sink.is_empty()).then(|| format!("pulse/{sink}"))
    }
}
