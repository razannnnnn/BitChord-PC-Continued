//! Full screen on Windows, in one step. winit takes the title bar off first and
//! resizes the window afterwards; in between Windows paints the frame unthemed (the
//! old Windows 7 look) and the new area black until the app draws a frame at the new
//! size. Here the style and size change together with painting held off, and the
//! window erases to a dark background instead of black.
//!
//! The window is also made one pixel taller than the monitor: graphics drivers treat
//! an OpenGL window that exactly covers it as exclusive full screen, and blank the
//! whole screen for a frame each time they switch in or out of that mode.

/// The main window, from `main`.
#[cfg_attr(not(windows), allow(unused_variables))]
pub fn set_hwnd(hwnd: *mut std::ffi::c_void) {
    #[cfg(windows)]
    imp::init(hwnd as usize);
}

/// Enter or leave full screen. False when this platform (or a missing window handle)
/// leaves it to winit.
pub fn set(on: bool) -> bool {
    #[cfg(windows)]
    return imp::set(on);
    #[cfg(not(windows))]
    {
        let _ = on;
        false
    }
}

/// The work area (the monitor less the taskbar) of the monitor the window is on, in
/// physical pixels. None where the app can't ask (not Windows, no window handle yet).
pub fn work_area() -> Option<egui::Rect> {
    #[cfg(windows)]
    return imp::work_area();
    #[cfg(not(windows))]
    None
}

/// Whether some of `rect` (physical pixels) is on a connected monitor. True where the
/// app can't ask.
pub fn on_a_monitor(rect: egui::Rect) -> bool {
    #[cfg(windows)]
    return imp::on_a_monitor(rect);
    #[cfg(not(windows))]
    {
        let _ = rect;
        true
    }
}

/// Round the window's corners (`radius` in physical pixels); None gives them back.
/// Used by the mini player's pill-shaped strip.
#[cfg_attr(not(windows), allow(unused_variables))]
pub fn set_rounded(radius: Option<f32>) {
    #[cfg(windows)]
    imp::rounded(radius);
}

/// Keep the window above the rest, or give that back. False where this platform (or a
/// window handle not yet taken) leaves it to winit, so the caller sends the command instead.
#[cfg_attr(not(windows), allow(unused_variables))]
pub fn set_topmost(on: bool) -> bool {
    #[cfg(windows)]
    return imp::topmost(on);
    #[cfg(not(windows))]
    false
}

/// Prevent the display from sleeping while active (e.g. Now Playing / fullscreen).
#[cfg_attr(not(windows), allow(unused_variables))]
pub fn set_keep_awake(on: bool) {
    #[cfg(windows)]
    imp::keep_awake(on);
}

/// Whether BitChord is registered to launch automatically when the user signs in to Windows.
pub fn autostart_enabled() -> bool {
    #[cfg(windows)]
    return imp::autostart_enabled();
    #[cfg(not(windows))]
    false
}

/// Register or unregister per-user autostart on Windows (`HKCU\...\Run`).
#[cfg_attr(not(windows), allow(dead_code, unused_variables))]
pub fn set_autostart(on: bool) -> anyhow::Result<()> {
    #[cfg(windows)]
    return imp::set_autostart(on);
    #[cfg(not(windows))]
    anyhow::bail!("autostart is only supported on Windows")
}

#[cfg(windows)]
mod imp {
    use std::sync::{Mutex, OnceLock};

    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        CreateRoundRectRgn, CreateSolidBrush, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromRect, MonitorFromWindow, RDW_ALLCHILDREN, RDW_ERASE,
        RDW_FRAME, RDW_INVALIDATE, RedrawWindow, SetWindowRgn,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GCLP_HBRBACKGROUND, GWL_EXSTYLE, GWL_STYLE, HWND_NOTOPMOST, HWND_TOPMOST, GetClientRect, GetWindowLongW, GetWindowPlacement, IsZoomed, SW_RESTORE, ShowWindow, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOCOPYBITS,
        SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SendMessageW, SetClassLongPtrW, SetWindowLongW, SetWindowPlacement, SetWindowPos, WINDOWPLACEMENT, WM_SETREDRAW, WS_CAPTION, WS_EX_CLIENTEDGE,
        WS_EX_DLGMODALFRAME, WS_EX_STATICEDGE, WS_EX_WINDOWEDGE, WS_MAXIMIZE, WS_THICKFRAME,
    };

    static WINDOW: OnceLock<usize> = OnceLock::new();

    /// The window's style and placement from before full screen.
    struct Saved {
        style: i32,
        ex_style: i32,
        placement: WINDOWPLACEMENT,
    }

    // SAFETY: plain data; only touched on the UI thread, under the mutex.
    unsafe impl Send for Saved {}

    static SAVED: Mutex<Option<Saved>> = Mutex::new(None);

    pub fn init(hwnd: usize) {
        if WINDOW.set(hwnd).is_err() {
            return;
        }
        // Area the app hasn't drawn yet (just after a resize) shows this, not black.
        // SAFETY: a brush for the window's own class, kept for the process's lifetime.
        unsafe {
            let brush = CreateSolidBrush(COLORREF(0x000F_0B0D));
            SetClassLongPtrW(HWND(hwnd as *mut _), GCLP_HBRBACKGROUND, brush.0 as isize);
        }
    }

    pub fn work_area() -> Option<egui::Rect> {
        let &h = WINDOW.get()?;
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        // SAFETY: the app's own window; `info` is ours and sized.
        unsafe { GetMonitorInfoW(MonitorFromWindow(HWND(h as *mut _), MONITOR_DEFAULTTONEAREST), &mut info) }.as_bool().then(|| {
            let r = info.rcWork;
            egui::Rect::from_min_max(egui::pos2(r.left as f32, r.top as f32), egui::pos2(r.right as f32, r.bottom as f32))
        })
    }

    pub fn on_a_monitor(rect: egui::Rect) -> bool {
        let r = RECT { left: rect.left() as i32, top: rect.top() as i32, right: rect.right() as i32, bottom: rect.bottom() as i32 };
        // SAFETY: plain query.
        !unsafe { MonitorFromRect(&r, MONITOR_DEFAULTTONULL) }.is_invalid()
    }

    /// The strip's pin, straight to the window manager. winit posts its own change to the
    /// window's thread (`SWP_ASYNCWINDOWPOS`) and can leave it unapplied while another app
    /// is being raised; this one has landed before it returns.
    pub fn topmost(on: bool) -> bool {
        let Some(&h) = WINDOW.get() else { return false };
        // SAFETY: the app's own window; the place and size don't change and it isn't raised.
        unsafe { SetWindowPos(HWND(h as *mut _), Some(if on { HWND_TOPMOST } else { HWND_NOTOPMOST }), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) }.is_ok()
    }

    /// The last region applied: inner size and radius, in pixels.
    static ROUNDED: Mutex<Option<(i32, i32, i32)>> = Mutex::new(None);

    pub fn rounded(radius: Option<f32>) {
        let Some(&h) = WINDOW.get() else { return };
        let hwnd = HWND(h as *mut _);
        let mut rc = RECT::default();
        // SAFETY: plain query of the app's own window.
        if unsafe { GetClientRect(hwnd, &mut rc) }.is_err() {
            return;
        }
        let (w, ht) = (rc.right - rc.left, rc.bottom - rc.top);
        let r = radius.map_or(0, |r| r.round().max(0.0) as i32);
        let mut last = ROUNDED.lock().unwrap();
        if *last == Some((w, ht, r)) {
            return;
        }
        *last = Some((w, ht, r));
        // SAFETY: the region is ours, and the system takes it over on success.
        unsafe {
            if r == 0 {
                let _ = SetWindowRgn(hwnd, None, true);
            } else {
                let region = CreateRoundRectRgn(0, 0, w + 1, ht + 1, r * 2, r * 2);
                if !region.is_invalid() {
                    let _ = SetWindowRgn(hwnd, Some(region), true);
                }
            }
        }
    }

    pub fn set(on: bool) -> bool {
        let Some(&h) = WINDOW.get() else { return false };
        let hwnd = HWND(h as *mut _);
        let mut saved = SAVED.lock().unwrap();
        if on == saved.is_some() {
            return true;
        }
        // SAFETY: the app's own window, on its UI thread; every struct passed is ours.
        unsafe {
            SendMessageW(hwnd, WM_SETREDRAW, Some(WPARAM(0)), None);
            if on {
                let style = GetWindowLongW(hwnd, GWL_STYLE);
                let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE);
                let mut placement = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
                let _ = GetWindowPlacement(hwnd, &mut placement);
                let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
                let _ = GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info);
                let r = info.rcMonitor;
                // winit keeps a maximized window without the system frame (the app's own
                // title bar) to the work area, which would leave the taskbar's strip out:
                // restore it first. The saved placement maximizes it again on the way out.
                if IsZoomed(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }
                SetWindowLongW(hwnd, GWL_STYLE, style & !((WS_CAPTION | WS_THICKFRAME | WS_MAXIMIZE).0 as i32));
                let edges = WS_EX_DLGMODALFRAME | WS_EX_WINDOWEDGE | WS_EX_CLIENTEDGE | WS_EX_STATICEDGE;
                SetWindowLongW(hwnd, GWL_EXSTYLE, ex_style & !(edges.0 as i32));
                // No copying the old picture to its old spot: until the app draws a frame
                // at the new size, the window shows its plain dark background.
                let flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_NOCOPYBITS;
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top + 1, flags);
                *saved = Some(Saved { style, ex_style, placement });
            } else if let Some(s) = saved.take() {
                SetWindowLongW(hwnd, GWL_STYLE, s.style);
                SetWindowLongW(hwnd, GWL_EXSTYLE, s.ex_style);
                let _ = SetWindowPlacement(hwnd, &s.placement);
                let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
            }
            SendMessageW(hwnd, WM_SETREDRAW, Some(WPARAM(1)), Some(LPARAM(0)));
            let _ = RedrawWindow(Some(hwnd), None, None, RDW_ERASE | RDW_FRAME | RDW_INVALIDATE | RDW_ALLCHILDREN);
        }
        true
    }

    pub fn keep_awake(on: bool) {
        use std::sync::atomic::{AtomicBool, Ordering};
        static AWAKE: AtomicBool = AtomicBool::new(false);
        if AWAKE.swap(on, Ordering::Relaxed) == on {
            return;
        }
        const ES_SYSTEM_REQUIRED: u32 = 0x0000_0001;
        const ES_DISPLAY_REQUIRED: u32 = 0x0000_0002;
        const ES_CONTINUOUS: u32 = 0x8000_0000;
        unsafe extern "system" {
            fn SetThreadExecutionState(es_flags: u32) -> u32;
        }
        let flags = if on { ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS };
        // SAFETY: thread-local Win32 power state hint.
        unsafe {
            SetThreadExecutionState(flags);
        }
    }

    const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    const RUN_VALUE: &str = "BitChord";

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn autostart_enabled() -> bool {
        use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, KEY_READ, REG_VALUE_TYPE, RegCloseKey, RegOpenKeyExW, RegQueryValueExW};
        use windows::core::PCWSTR;
        let subkey = wide(RUN_KEY);
        let name = wide(RUN_VALUE);
        let mut hkey = HKEY::default();
        // SAFETY: null-terminated UTF-16 registry path on HKCU.
        if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(subkey.as_ptr()), Some(0), KEY_READ, &mut hkey) }.is_err() {
            return false;
        }
        let mut ty = REG_VALUE_TYPE::default();
        let mut len = 0u32;
        let ok = unsafe { RegQueryValueExW(hkey, PCWSTR(name.as_ptr()), None, Some(&mut ty), None, Some(&mut len)) }.is_ok() && len > 2;
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        ok
    }

    pub fn set_autostart(on: bool) -> anyhow::Result<()> {
        use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW};
        use windows::core::PCWSTR;
        let subkey = wide(RUN_KEY);
        let name = wide(RUN_VALUE);
        let mut hkey = HKEY::default();
        // SAFETY: opening user's Run key with write access.
        let res = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(subkey.as_ptr()), Some(0), KEY_SET_VALUE, &mut hkey) };
        anyhow::ensure!(res.is_ok(), "couldn't open Windows Run key");
        let out = if on {
            let exe = std::env::current_exe()?;
            let cmd = format!("\"{}\"", exe.display());
            let data = wide(&cmd);
            let bytes = unsafe { std::slice::from_raw_parts(data.as_ptr() as *const u8, data.len() * 2) };
            let r = unsafe { RegSetValueExW(hkey, PCWSTR(name.as_ptr()), Some(0), REG_SZ, Some(bytes)) };
            if r.is_ok() { Ok(()) } else { Err(anyhow::anyhow!("couldn't write autostart entry")) }
        } else {
            let _ = unsafe { RegDeleteValueW(hkey, PCWSTR(name.as_ptr())) };
            Ok(())
        };
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        out
    }
}
