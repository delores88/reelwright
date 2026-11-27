//! A small local window which stays usable while a provider waits for its browser.
use super::wide;
use anyhow::{Context, Result, ensure};
use std::{
    mem::size_of,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{ERROR_CLASS_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, WPARAM},
    Graphics::Gdi::{COLOR_BTNFACE, GetSysColorBrush},
    System::LibraryLoader::GetModuleHandleW,
    UI::WindowsAndMessaging::*,
};

#[derive(Debug)]
pub(super) struct Cancelled;
impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Pixabay visit cancelled.")
    }
}
impl std::error::Error for Cancelled {}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_CLOSE || (msg == WM_COMMAND && w & 0xffff == IDCANCEL as usize) {
        unsafe {
            DestroyWindow(hwnd);
        }
        return 0;
    }
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

pub(super) struct Progress(HWND);
impl Progress {
    pub(super) fn show(label: &str) -> Result<Self> {
        let class = wide("ReelwrightPixabayVisit");
        let instance = unsafe { GetModuleHandleW(null()) };
        let spec = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            hInstance: instance,
            lpfnWndProc: Some(window_proc),
            lpszClassName: class.as_ptr(),
            hCursor: unsafe { LoadCursorW(null_mut(), IDC_ARROW) },
            hbrBackground: unsafe { GetSysColorBrush(COLOR_BTNFACE) },
            ..Default::default()
        };
        ensure!(
            unsafe { RegisterClassExW(&spec) } != 0
                || unsafe { GetLastError() } == ERROR_CLASS_ALREADY_EXISTS,
            "Windows could not create the browser visit controls."
        );
        let window = unsafe {
            CreateWindowExW(
                WS_EX_APPWINDOW,
                class.as_ptr(),
                wide("Reelwright · Pixabay").as_ptr(),
                WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_OVERLAPPED,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                400,
                125,
                null_mut(),
                null_mut(),
                instance,
                null(),
            )
        };
        ensure!(
            !window.is_null(),
            "Windows could not open the browser visit controls."
        );
        let progress = Self(window);
        let text = unsafe {
            CreateWindowExW(
                0,
                wide("STATIC").as_ptr(),
                wide(label).as_ptr(),
                WS_CHILD | WS_VISIBLE,
                12,
                8,
                368,
                32,
                window,
                null_mut(),
                instance,
                null(),
            )
        };
        let button = unsafe {
            CreateWindowExW(
                0,
                wide("BUTTON").as_ptr(),
                wide("Cancel browser visit").as_ptr(),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP,
                12,
                44,
                175,
                28,
                window,
                IDCANCEL as _,
                instance,
                null(),
            )
        };
        ensure!(
            !text.is_null() && !button.is_null(),
            "Windows could not display the cancel button."
        );
        unsafe {
            ShowWindow(window, SW_SHOWNOACTIVATE);
        }
        progress.check()?;
        Ok(progress)
    }

    pub(super) fn check(&self) -> Result<()> {
        let mut msg = MSG::default();
        while unsafe { PeekMessageW(&mut msg, self.0, 0, 0, PM_REMOVE) } != 0 {
            if msg.message == WM_KEYDOWN && msg.wParam == 27 {
                unsafe {
                    DestroyWindow(self.0);
                }
                break;
            }
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        (unsafe { IsWindow(self.0) } != 0)
            .then_some(())
            .context(Cancelled)
    }
}
impl Drop for Progress {
    fn drop(&mut self) {
        if unsafe { IsWindow(self.0) } != 0 {
            unsafe {
                DestroyWindow(self.0);
            }
        }
    }
}
