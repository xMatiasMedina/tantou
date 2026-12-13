//! Windows shell integration: the acrylic backdrop, title-bar tint, the system
//! accent palette and default-app status. Other platforms get inert fallbacks.

/// Name under `HKCU\Software\RegisteredApplications`, written by the installer.
pub const REGISTERED_APP_NAME: &str = "Tantou";

#[cfg(windows)]
mod imp {
    use super::REGISTERED_APP_NAME;
    use crate::glass::{self, Backdrop};
    use std::path::PathBuf;
    use windows::Win32::Foundation::{COLORREF, ERROR_SUCCESS, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::Graphics::Dwm::{
        DWM_SYSTEMBACKDROP_TYPE, DWMSBT_TRANSIENTWINDOW, DWMWA_CAPTION_COLOR,
        DWMWA_SYSTEMBACKDROP_TYPE, DwmSetWindowAttribute,
    };
    use windows::Win32::System::Registry::{
        HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_BINARY, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
        RegGetValueW,
    };
    use windows::Win32::UI::Shell::{
        ASSOCF_NONE, ASSOCSTR_EXECUTABLE, AssocQueryStringW, DefSubclassProc, RemoveWindowSubclass,
        SetWindowSubclass, ShellExecuteW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{SW_SHOWNORMAL, WM_NCACTIVATE, WM_NCDESTROY};
    use windows::core::{HSTRING, PCWSTR, PWSTR, w};

    /// Paints the native caption bar in `rgb` so it merges with the app's background.
    /// Windows 10 has no caption colour attribute; the call then fails harmlessly.
    pub fn tint_caption(hwnd: HWND, rgb: [u8; 3]) {
        let color =
            COLORREF(u32::from(rgb[0]) | (u32::from(rgb[1]) << 8) | (u32::from(rgb[2]) << 16));
        let size = u32::try_from(size_of::<COLORREF>()).unwrap_or(4);
        // SAFETY: `color` outlives the call and `size` is its exact size.
        let _ = unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_CAPTION_COLOR,
                std::ptr::from_ref(&color).cast(),
                size,
            )
        };
    }

    /// Whether Windows can draw its acrylic glass behind Tantou's windows: Windows 11
    /// 22H2 or later, with Personalization › Colors › Transparency effects on.
    pub fn acrylic_available() -> bool {
        windows_build().is_some_and(super::is_acrylic_build) && transparency_effects_on()
    }

    /// Has Windows draw acrylic under the window, the material of its own menus:
    /// whatever is behind the window, blurred and tinted. False if Windows refuses.
    pub fn use_acrylic(hwnd: HWND) -> bool {
        let kind = DWMSBT_TRANSIENTWINDOW;
        let size = u32::try_from(size_of::<DWM_SYSTEMBACKDROP_TYPE>()).unwrap_or(4);
        // SAFETY: `kind` outlives the call and `size` is its exact size.
        unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE,
                std::ptr::from_ref(&kind).cast(),
                size,
            )
        }
        .is_ok()
    }

    /// The Windows build number, such as 26100.
    fn windows_build() -> Option<u32> {
        let mut buf = [0u16; 16];
        let mut len = u32::try_from(size_of_val(&buf)).unwrap_or(32);
        // SAFETY: `buf`/`len` describe a valid writable buffer (length in bytes) for the call.
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"),
                w!("CurrentBuildNumber"),
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&raw mut len),
            )
        };
        if status != ERROR_SUCCESS {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end]).trim().parse().ok()
    }

    /// Personalization › Colors › Transparency effects. Windows' default, when unset, is on.
    fn transparency_effects_on() -> bool {
        user_dword(PERSONALIZE, w!("EnableTransparency")) != Some(0)
    }

    const PERSONALIZE: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");

    /// A DWORD value under `HKEY_CURRENT_USER`.
    fn user_dword(key: PCWSTR, value: PCWSTR) -> Option<u32> {
        let mut data = 0u32;
        let mut len = u32::try_from(size_of::<u32>()).unwrap_or(4);
        // SAFETY: `data`/`len` describe a valid writable DWORD for the duration of the call.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key,
                value,
                RRF_RT_REG_DWORD,
                None,
                Some(std::ptr::from_mut(&mut data).cast()),
                Some(&raw mut len),
            )
        };
        (status == ERROR_SUCCESS).then_some(data)
    }

    /// The accent shade Windows tints Start and the taskbar with, when Personalization ›
    /// Colors › "Show accent color on Start and taskbar" is on. With an automatic
    /// accent colour, Windows picks it from the wallpaper.
    pub fn glass_tint() -> Option<[u8; 3]> {
        // TANTOU_ACCENT=r,g,b stands in for the accent, to check the tinting without
        // changing the user's Windows colours.
        if let Some(rgb) = std::env::var("TANTOU_ACCENT").ok().and_then(|v| {
            let parts: Vec<u8> = v.split(',').filter_map(|c| c.trim().parse().ok()).collect();
            <[u8; 3]>::try_from(parts).ok()
        }) {
            return Some(rgb);
        }
        if user_dword(PERSONALIZE, w!("ColorPrevalence")) != Some(1) {
            return None;
        }
        user_dword(
            w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Accent"),
            w!("StartColorMenu"),
        )
        .map(|abgr| {
            let [r, g, b, _] = abgr.to_le_bytes();
            [r, g, b]
        })
        .or_else(|| accent_palette()?.get(4).copied())
    }

    /// Gives the window its icons from a square RGBA image (`from` pixels a side), each
    /// shrunk to the exact size Windows uses at the window's DPI: the big one for the
    /// taskbar and Alt+Tab, the small one for the title bar.
    pub fn set_window_icons(hwnd: HWND, rgba: &[u8], from: u32) {
        use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateIcon, ICON_BIG, ICON_SMALL, SM_CXICON, SM_CXSMICON, SendMessageW, WM_SETICON,
        };
        if rgba.len() != (from * from * 4) as usize {
            return;
        }
        // SAFETY: plain queries on a live window handle.
        let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
        for (kind, metric) in [(ICON_BIG, SM_CXICON), (ICON_SMALL, SM_CXSMICON)] {
            // SAFETY: as above.
            let size = unsafe { GetSystemMetricsForDpi(metric, dpi) }.clamp(16, 256) as u32;
            let pixels = crate::icon_tint::shrink(rgba, from, size);
            let bgra: Vec<u8> = pixels
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|&[r, g, b, a]| [b, g, r, a])
                .collect();
            // With 32-bit colour the alpha channel draws the shape; the mask stays empty.
            let mask = vec![0u8; size.div_ceil(16) as usize * 2 * size as usize];
            // SAFETY: both buffers are sized for a `size` x `size` icon as CreateIcon
            // expects; the window keeps the icon for its lifetime (a few per window).
            unsafe {
                if let Ok(icon) = CreateIcon(
                    None,
                    size as i32,
                    size as i32,
                    1,
                    32,
                    mask.as_ptr(),
                    bgra.as_ptr(),
                ) {
                    SendMessageW(
                        hwnd,
                        WM_SETICON,
                        Some(WPARAM(kind as usize)),
                        Some(LPARAM(icon.0 as isize)),
                    );
                }
            }
        }
    }

    /// Gives the window its own taskbar identity. Windows otherwise matches the window to
    /// Tantou's Start-menu shortcut and shows that shortcut's (red) icon on the taskbar,
    /// whatever icon the window sets; with an identity of its own the window's icon shows.
    /// Pinning such a window keeps working: it relaunches `relaunch` under `name`.
    pub fn set_window_app_id(
        hwnd: HWND,
        id: &str,
        relaunch: &str,
        name: &str,
    ) -> windows::core::Result<()> {
        use windows::Win32::Storage::EnhancedStorage::{
            PKEY_AppUserModel_ID, PKEY_AppUserModel_RelaunchCommand,
            PKEY_AppUserModel_RelaunchDisplayNameResource,
        };
        use windows::Win32::System::Com::StructuredStorage::{
            PROPVARIANT, PVCHF_DEFAULT, PropVariantChangeType,
        };
        use windows::Win32::System::Variant::VT_LPWSTR;
        use windows::Win32::UI::Shell::PropertiesSystem::{
            IPropertyStore, SHGetPropertyStoreForWindow,
        };

        // The taskbar reads these as plain wide strings, not the BSTRs `From<&str>` makes.
        fn wide(text: &str) -> windows::core::Result<PROPVARIANT> {
            let mut out = PROPVARIANT::default();
            // SAFETY: both PROPVARIANTs are valid; `out` owns the converted copy.
            unsafe {
                PropVariantChangeType(&mut out, &PROPVARIANT::from(text), PVCHF_DEFAULT, VT_LPWSTR)?
            };
            Ok(out)
        }
        // SAFETY: a live window handle; the store is released when it drops.
        unsafe {
            let store: IPropertyStore = SHGetPropertyStoreForWindow(hwnd)?;
            store.SetValue(&PKEY_AppUserModel_RelaunchCommand, &wide(relaunch)?)?;
            store.SetValue(&PKEY_AppUserModel_RelaunchDisplayNameResource, &wide(name)?)?;
            store.SetValue(&PKEY_AppUserModel_ID, &wide(id)?)?;
            store.Commit()
        }
    }

    /// Tells Tantou's subclass apart from others on the same window.
    const CAPTION_SUBCLASS: usize = 0x7A47;

    /// Recolours the title bar whenever Windows activates or deactivates the window:
    /// Windows flattens the acrylic of an inactive window, and the title bar must
    /// keep matching the glass below it. Must run on the window's own thread.
    pub fn follow_activation(hwnd: HWND, acrylic: bool) -> bool {
        // SAFETY: `recolour_caption` has the subclass procedure's signature and stays
        // valid for the program's lifetime; it removes itself when the window goes.
        unsafe {
            SetWindowSubclass(
                hwnd,
                Some(recolour_caption),
                CAPTION_SUBCLASS,
                usize::from(acrylic),
            )
        }
        .as_bool()
    }

    unsafe extern "system" fn recolour_caption(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _id: usize,
        acrylic: usize,
    ) -> LRESULT {
        match msg {
            WM_NCACTIVATE => {
                let backdrop = match (acrylic != 0, wparam.0 != 0) {
                    (false, _) => Backdrop::Solid,
                    (true, true) => Backdrop::Acrylic,
                    (true, false) => Backdrop::AcrylicInactive,
                };
                tint_caption(hwnd, glass::caption(glass_tint(), backdrop));
            }
            WM_NCDESTROY => {
                // SAFETY: removes the subclass `follow_activation` installed on this window.
                let _ =
                    unsafe { RemoveWindowSubclass(hwnd, Some(recolour_caption), CAPTION_SUBCLASS) };
            }
            _ => {}
        }
        // SAFETY: hands the message on, unchanged, to the window's next handler.
        unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
    }

    /// The user's accent palette, lightest to darkest (7 colours), from Personalization settings.
    pub fn accent_palette() -> Option<Vec<[u8; 3]>> {
        let mut data = [0u8; 32];
        let mut len = u32::try_from(data.len()).unwrap_or(32);
        // SAFETY: `data`/`len` describe a valid writable buffer for the duration of the call.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Accent"),
                w!("AccentPalette"),
                RRF_RT_REG_BINARY,
                None,
                Some(data.as_mut_ptr().cast()),
                Some(&raw mut len),
            )
        };
        if status != ERROR_SUCCESS || len < 28 {
            return None;
        }
        let (pixels, _) = data.as_chunks::<4>();
        Some(
            pixels
                .iter()
                .take(7)
                .map(|&[r, g, b, _]| [r, g, b])
                .collect(),
        )
    }

    /// The program Windows launches for `.pdf` files.
    pub fn default_pdf_handler() -> Option<PathBuf> {
        let mut len = 0u32;
        // SAFETY: a null output buffer asks only for the required length.
        let _ = unsafe {
            AssocQueryStringW(
                ASSOCF_NONE,
                ASSOCSTR_EXECUTABLE,
                w!(".pdf"),
                w!("open"),
                None,
                &raw mut len,
            )
        };
        if len == 0 {
            return None;
        }
        let mut buf = vec![0u16; usize::try_from(len).ok()?];
        // SAFETY: `buf` holds `len` UTF-16 units, as the first call requested.
        let hr = unsafe {
            AssocQueryStringW(
                ASSOCF_NONE,
                ASSOCSTR_EXECUTABLE,
                w!(".pdf"),
                w!("open"),
                Some(PWSTR(buf.as_mut_ptr())),
                &raw mut len,
            )
        };
        if hr.is_err() {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(PathBuf::from(String::from_utf16_lossy(&buf[..end])))
    }

    /// Opens Settings › Default apps on Tantou's page, where one click makes it the PDF default.
    pub fn open_default_apps_settings() -> bool {
        let uri = HSTRING::from(format!(
            "ms-settings:defaultapps?registeredAppUser={REGISTERED_APP_NAME}"
        ));
        // SAFETY: all strings are valid null-terminated UTF-16 for the duration of the call.
        let result = unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                &uri,
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        // ShellExecute reports success with a value greater than 32.
        result.0 as usize > 32
    }
}

#[cfg(windows)]
pub use imp::{
    accent_palette, acrylic_available, default_pdf_handler, follow_activation, glass_tint,
    open_default_apps_settings, set_window_app_id, set_window_icons, tint_caption, use_acrylic,
};

/// First Windows 11 build (22H2) whose window manager draws acrylic behind an app's own window.
const FIRST_ACRYLIC_BUILD: u32 = 22621;

/// Whether Windows `build` can draw acrylic behind an app's window.
fn is_acrylic_build(build: u32) -> bool {
    build >= FIRST_ACRYLIC_BUILD
}

#[cfg(not(windows))]
pub fn acrylic_available() -> bool {
    false
}

#[cfg(not(windows))]
pub fn glass_tint() -> Option<[u8; 3]> {
    None
}

#[cfg(not(windows))]
pub fn accent_palette() -> Option<Vec<[u8; 3]>> {
    None
}

#[cfg(not(windows))]
pub fn default_pdf_handler() -> Option<std::path::PathBuf> {
    None
}

#[cfg(not(windows))]
pub fn open_default_apps_settings() -> bool {
    false
}

/// Whether this executable is the one Windows uses for `.pdf` files.
pub fn is_default_pdf_app() -> bool {
    let (Some(handler), Ok(me)) = (default_pdf_handler(), std::env::current_exe()) else {
        return false;
    };
    let normalize = |p: std::path::PathBuf| {
        dunce::canonicalize(&p)
            .unwrap_or(p)
            .to_string_lossy()
            .to_lowercase()
    };
    normalize(handler) == normalize(me)
}

/// `#rrggbb` for an RGB triple.
pub fn hex(rgb: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_should_format_lowercase_with_leading_zeros() {
        assert_eq!(hex([0, 120, 212]), "#0078d4");
    }

    #[test]
    fn acrylic_should_need_windows_11_22h2() {
        assert_eq!(
            [19045, 22000, 22621, 26100].map(is_acrylic_build),
            [false, false, true, true]
        );
    }
}
