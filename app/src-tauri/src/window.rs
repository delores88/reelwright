//! The main window as a Windows window: where it opens, remembering where the
//! user left it, and Windows 11's snap layouts on its own maximize button.
//!
//! **Size and place.** The first run opens proportional to the monitor's work
//! area (80% of its width, 85% of its height, never wider than 1.9 times its
//! height, never under the 960 x 600 minimum), centred. On close the size,
//! position and whether it was maximized are kept in the app's `settings.json`
//! under `window` (beside `library_root` and `check_updates_automatically`),
//! and the next launch opens there, unless no monitor shows that place's title
//! strip any more (a monitor was unplugged), when it opens as on a first run.
//! The window is created hidden (`visible: false`) and shown once it is placed.
//!
//! **Snap layouts.** The title bar is drawn by the window (`decorations:
//! false`), so Windows never sees a maximize button and does not offer snap
//! layouts when the pointer rests on it. The window reports where its maximize
//! button is (`window_caption`), and a small child window of the app's own,
//! over that button and above the web view, answers `WM_NCHITTEST` with
//! `HTMAXBUTTON`, the way Windows Terminal's caption does. It is layered with
//! no redirection surface, so it draws nothing: the button the window draws
//! stays what is seen, and the pointer's hover and press are sent back to it
//! (`caption-hover`). A click there maximizes or restores the window. If the
//! child cannot be made, nothing changes: the drawn button works as before.
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Where the window was, in physical pixels (`outer_position`, `inner_size`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Placement {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
}

/// A monitor's work area (the screen without the taskbar), in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// The settings key the placement is kept under.
const KEY: &str = "window";
/// The window's minimum size in logical pixels (tauri.conf.json).
const MIN: (f64, f64) = (960.0, 600.0);

fn min_size(scale: f64) -> (u32, u32) {
    ((MIN.0 * scale).round() as u32, (MIN.1 * scale).round() as u32)
}

/// The first run's place: proportional to the work area, centred in it.
pub fn first_place(work: Area, scale: f64) -> Placement {
    let (min_w, min_h) = min_size(scale);
    let height = ((work.height as f64 * 0.85).round() as u32).max(min_h).min(work.height.max(1));
    let width = ((work.width as f64 * 0.80).round() as u32)
        .min((height as f64 * 1.9).round() as u32)
        .max(min_w)
        .min(work.width.max(1));
    Placement {
        x: work.x + (work.width.saturating_sub(width) / 2) as i32,
        y: work.y + (work.height.saturating_sub(height) / 2) as i32,
        width,
        height,
        maximized: false,
    }
}

/// Whether a monitor still shows enough of the saved place's title strip (the
/// top 40 px) to take hold of it: at least 160 px wide and 24 px tall of it.
fn reachable(p: &Placement, monitors: &[Area]) -> bool {
    monitors.iter().any(|m| {
        let left = p.x.max(m.x);
        let right = (p.x + p.width as i32).min(m.x + m.width as i32);
        let top = p.y.max(m.y);
        let bottom = (p.y + 40).min(m.y + m.height as i32);
        right - left >= 160 && bottom - top >= 24
    })
}

/// Where to open: the saved place when a monitor shows it (its size kept
/// between the minimum and the monitor it is on), otherwise the first run's.
pub fn opening_place(saved: Option<Placement>, monitors: &[Area], primary: Area, scale: f64) -> Placement {
    let Some(saved) = saved.filter(|p| p.width > 0 && p.height > 0 && reachable(p, monitors)) else {
        return first_place(primary, scale);
    };
    let (min_w, min_h) = min_size(scale);
    let on = monitors
        .iter()
        .copied()
        .find(|m| saved.x >= m.x && saved.x < m.x + m.width as i32 && saved.y >= m.y && saved.y < m.y + m.height as i32)
        .unwrap_or(primary);
    Placement {
        width: saved.width.max(min_w).min(on.width.max(min_w)),
        height: saved.height.max(min_h).min(on.height.max(min_h)),
        ..saved
    }
}

/// The placement kept in the settings file, if any (none when the file
/// cannot be read: the window then opens as on a first run).
pub fn saved(file: &Path) -> Option<Placement> {
    rw_studio::location::read_settings(file)
        .ok()
        .flatten()
        .and_then(|m| m.get(KEY).cloned())
        .and_then(|v| serde_json::from_value(v).ok())
}

/// Keep the placement in the settings file through the one settings writer
/// (`rw_studio::location::edit_settings`: locked, only this key changed,
/// replaced atomically). A settings file that cannot be read is left as it is.
pub fn save(file: &Path, placement: &Placement) -> Result<(), String> {
    let value = serde_json::to_value(placement).map_err(|_| "The window's place could not be saved.")?;
    rw_studio::location::edit_settings(file, |map| {
        map.insert(KEY.into(), value);
        Ok(())
    })
    .map_err(|e| format!("The window's place could not be saved. {} {}", e.detail, e.fix))
}

/* ------------------------------------------------------------ the app's window */

/// The last place the window had while it was neither maximized nor minimized.
static NORMAL: std::sync::Mutex<Option<Placement>> = std::sync::Mutex::new(None);

fn area(m: &tauri::Monitor) -> Area {
    let w = m.work_area();
    Area { x: w.position.x, y: w.position.y, width: w.size.width, height: w.size.height }
}

/// Whether a page may have the camera and the microphone without WebView2's own prompt (0.9.0,
/// the Recorder's camera and screen takes): only the app's own page, `http://tauri.localhost`
/// (or the developer's server on localhost in a debug build). Any other page gets WebView2's
/// default. Windows' privacy switches decide either way.
pub fn allow_media(url: &str) -> bool {
    let Ok(u) = tauri::Url::parse(url) else { return false };
    match (u.scheme(), u.host_str()) {
        ("http" | "https", Some("tauri.localhost")) | ("tauri", Some("localhost")) => true,
        ("http", Some("localhost")) => cfg!(debug_assertions),
        _ => false,
    }
}

/// Make the main window from tauri.conf.json's `main` (whose `create` is false, so Tauri leaves it
/// to this), exactly as Tauri would, plus one thing: the camera and microphone are allowed for the
/// app's own page, so WebView2's prompt never shows and can't be left on Block. Its place, size,
/// title bar and everything else come from the same config entry; `open` then places and shows it.
pub fn build(app: &tauri::AppHandle) -> tauri::Result<()> {
    use tauri::webview::{PageLoadEvent, PermissionKind, PermissionResponse};
    let Some(config) = app.config().app.windows.iter().find(|w| w.label == "main").cloned() else { return Ok(()) };
    // The page's address (the permission request doesn't carry it), taken when a page starts to
    // load: WebView2's ContentLoading, once a top-level navigation is committed and before any of
    // the new page's script runs. Not at NavigationStarting: a navigation can start and then be
    // cancelled (by a handler, window.stop(), a download or a 204), leaving the page as it was.
    let page = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let seen = std::sync::Arc::clone(&page);
    tauri::WebviewWindowBuilder::from_config(app, &config)?
        .on_page_load(move |_, load| {
            if load.event() == PageLoadEvent::Started {
                *seen.lock().unwrap_or_else(|p| p.into_inner()) = load.url().to_string();
            }
        })
        .on_permission_request(move |_, kind| {
            let own = allow_media(&page.lock().unwrap_or_else(|p| p.into_inner()));
            match kind {
                PermissionKind::Camera | PermissionKind::Microphone if own => PermissionResponse::Allow,
                _ => PermissionResponse::Default,
            }
        })
        .build()?;
    Ok(())
}

/// Place the hidden main window (saved place or first run), then show it.
/// Whatever fails, the window is shown.
pub fn open(app: &tauri::AppHandle) {
    use tauri::Manager;
    let Some(window) = app.get_webview_window("main") else { return };
    let placed = (|| -> Option<()> {
        let primary = window.primary_monitor().ok().flatten().or_else(|| window.current_monitor().ok().flatten())?;
        let monitors: Vec<Area> = window.available_monitors().ok()?.iter().map(area).collect();
        let saved = crate::studio::settings_file(app).as_deref().and_then(saved);
        let place = opening_place(saved, &monitors, area(&primary), primary.scale_factor());
        window.set_size(tauri::PhysicalSize::new(place.width, place.height)).ok()?;
        window.set_position(tauri::PhysicalPosition::new(place.x, place.y)).ok()?;
        if let Ok(mut normal) = NORMAL.lock() {
            *normal = Some(Placement { maximized: false, ..place });
        }
        if place.maximized {
            let _ = window.maximize();
        }
        Some(())
    })();
    if placed.is_none() {
        let _ = window.center();
    }
    let _ = window.show();
    let _ = window.set_focus();
}

/// Follow the window: remember its normal place as it moves and resizes, and
/// keep it (with whether it is maximized) when it closes.
pub fn follow(window: &tauri::Window, event: &tauri::WindowEvent) {
    use tauri::{Manager, WindowEvent};
    if window.label() != "main" {
        return;
    }
    match event {
        // Live Claude chats leave cleanly, so they don't linger on the phone as dead sessions.
        WindowEvent::Destroyed => rw_studio::live::close_all(),
        WindowEvent::Moved(_) | WindowEvent::Resized(_) => {
            let normal = !window.is_maximized().unwrap_or(true) && !window.is_minimized().unwrap_or(true);
            if let (true, Ok(at), Ok(size)) = (normal, window.outer_position(), window.inner_size()) {
                if size.width > 0 && size.height > 0 {
                    if let Ok(mut kept) = NORMAL.lock() {
                        *kept = Some(Placement { x: at.x, y: at.y, width: size.width, height: size.height, maximized: false });
                    }
                }
            }
        }
        WindowEvent::CloseRequested { .. } => {
            let maximized = window.is_maximized().unwrap_or(false);
            let normal = NORMAL.lock().ok().and_then(|p| *p);
            if let (Some(normal), Some(file)) = (normal, crate::studio::settings_file(window.app_handle())) {
                let _ = save(&file, &Placement { maximized, ..normal });
            }
        }
        _ => {}
    }
}

/// The maximize button's place, as the window lays it out (CSS pixels, from
/// the top left of the window). A zero width takes the snap target away.
#[tauri::command]
pub async fn window_caption(app: tauri::AppHandle, window: tauri::Window, x: f64, y: f64, width: f64, height: f64) -> Result<bool, String> {
    if window.label() != "main" {
        return Ok(false);
    }
    #[cfg(windows)]
    {
        let scale = window.scale_factor().map_err(|_| "The window's scale is unknown.")?;
        let parent = window.hwnd().map_err(|_| "The window has no handle.")?.0 as isize;
        let rect = [x, y, width, height].map(|v| (v * scale).round() as i32);
        let handle = app.clone();
        let (send, receive) = std::sync::mpsc::channel();
        app.run_on_main_thread(move || {
            let _ = send.send(caption::place(&handle, parent, rect));
        })
        .map_err(|_| "The window is closing.")?;
        Ok(receive.recv().unwrap_or(false))
    }
    #[cfg(not(windows))]
    {
        let _ = (app, x, y, width, height);
        Ok(false)
    }
}

#[cfg(windows)]
mod caption {
    //! The child window over the drawn maximize button (see the module notes).
    use std::ffi::c_void;
    use std::sync::{Mutex, OnceLock};
    use tauri::Emitter;

    type Hwnd = *mut c_void;
    const WM_NCHITTEST: u32 = 0x0084;
    const WM_NCMOUSEMOVE: u32 = 0x00A0;
    const WM_NCLBUTTONDOWN: u32 = 0x00A1;
    const WM_NCLBUTTONUP: u32 = 0x00A2;
    const WM_NCLBUTTONDBLCLK: u32 = 0x00A3;
    const WM_NCMOUSELEAVE: u32 = 0x02A2;
    const WM_MOUSEACTIVATE: u32 = 0x0021;
    const WM_SYSCOMMAND: u32 = 0x0112;
    const HTMAXBUTTON: isize = 9;
    const MA_NOACTIVATE: isize = 3;
    const SC_MAXIMIZE: usize = 0xF030;
    const SC_RESTORE: usize = 0xF120;
    const WS_CHILD: u32 = 0x4000_0000;
    const WS_CLIPSIBLINGS: u32 = 0x0400_0000;
    const WS_EX_LAYERED: u32 = 0x0008_0000;
    const WS_EX_NOREDIRECTIONBITMAP: u32 = 0x0020_0000;
    const WS_EX_NOACTIVATE: u32 = 0x0800_0000;
    const LWA_ALPHA: u32 = 0x2;
    const SWP_NOACTIVATE: u32 = 0x0010;
    const SWP_SHOWWINDOW: u32 = 0x0040;
    const SWP_HIDEWINDOW: u32 = 0x0080;
    const TME_LEAVE: u32 = 0x2;
    const TME_NONCLIENT: u32 = 0x10;
    const GA_ROOT: u32 = 2;
    const IDC_ARROW: usize = 32512;

    #[repr(C)]
    struct WndClassExW {
        size: u32,
        style: u32,
        proc_: unsafe extern "system" fn(Hwnd, u32, usize, isize) -> isize,
        cls_extra: i32,
        wnd_extra: i32,
        instance: *mut c_void,
        icon: *mut c_void,
        cursor: *mut c_void,
        background: *mut c_void,
        menu_name: *const u16,
        class_name: *const u16,
        icon_small: *mut c_void,
    }
    #[repr(C)]
    struct TrackMouse {
        size: u32,
        flags: u32,
        track: Hwnd,
        hover_time: u32,
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn RegisterClassExW(class: *const WndClassExW) -> u16;
        fn CreateWindowExW(ex: u32, class: *const u16, name: *const u16, style: u32, x: i32, y: i32, w: i32, h: i32, parent: Hwnd, menu: *mut c_void, instance: *mut c_void, param: *mut c_void) -> Hwnd;
        fn DefWindowProcW(hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> isize;
        fn SetWindowPos(hwnd: Hwnd, after: Hwnd, x: i32, y: i32, w: i32, h: i32, flags: u32) -> i32;
        fn SetLayeredWindowAttributes(hwnd: Hwnd, key: u32, alpha: u8, flags: u32) -> i32;
        fn IsWindow(hwnd: Hwnd) -> i32;
        fn IsZoomed(hwnd: Hwnd) -> i32;
        fn GetAncestor(hwnd: Hwnd, flags: u32) -> Hwnd;
        fn PostMessageW(hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> i32;
        fn TrackMouseEvent(track: *mut TrackMouse) -> i32;
        fn LoadCursorW(instance: *mut c_void, name: *const u16) -> *mut c_void;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleW(name: *const u16) -> *mut c_void;
    }

    /// The child window (as an integer, so the statics are Send), the app to tell, and the pointer's state.
    static CHILD: Mutex<isize> = Mutex::new(0);
    static APP: OnceLock<tauri::AppHandle> = OnceLock::new();
    static POINTER: Mutex<(bool, bool)> = Mutex::new((false, false));

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    fn tell(hover: bool, pressed: bool) {
        let changed = POINTER.lock().map(|mut p| std::mem::replace(&mut *p, (hover, pressed)) != (hover, pressed)).unwrap_or(true);
        if changed {
            if let Some(app) = APP.get() {
                let _ = app.emit("caption-hover", serde_json::json!({ "hover": hover, "pressed": pressed }));
            }
        }
    }

    unsafe extern "system" fn proc_(hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> isize {
        match msg {
            // Over the drawn maximize button: Windows 11 offers snap layouts on a resting pointer.
            WM_NCHITTEST => HTMAXBUTTON,
            WM_NCMOUSEMOVE => {
                let pressed = POINTER.lock().map(|p| p.1).unwrap_or(false);
                tell(true, pressed);
                let mut track = TrackMouse { size: std::mem::size_of::<TrackMouse>() as u32, flags: TME_LEAVE | TME_NONCLIENT, track: hwnd, hover_time: 0 };
                unsafe { TrackMouseEvent(&mut track) };
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
            WM_NCMOUSELEAVE => {
                tell(false, false);
                0
            }
            // Pressing and releasing are the button's: never the system's caption tracking (which would act on this child).
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK => {
                tell(true, true);
                0
            }
            WM_NCLBUTTONUP => {
                let pressed = POINTER.lock().map(|p| p.1).unwrap_or(false);
                tell(true, false);
                if pressed {
                    let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
                    if !root.is_null() {
                        let command = if unsafe { IsZoomed(root) } != 0 { SC_RESTORE } else { SC_MAXIMIZE };
                        unsafe { PostMessageW(root, WM_SYSCOMMAND, command, 0) };
                    }
                }
                0
            }
            // The web view keeps the keyboard.
            WM_MOUSEACTIVATE => MA_NOACTIVATE,
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    /// Make the child (once) and put it over `rect` (physical pixels in the
    /// parent's client area), above the web view. False when it can't be made.
    pub fn place(app: &tauri::AppHandle, parent: isize, rect: [i32; 4]) -> bool {
        let _ = APP.set(app.clone());
        let Ok(mut child) = CHILD.lock() else { return false };
        unsafe {
            if *child == 0 || IsWindow(*child as Hwnd) == 0 {
                let class = wide("ReelwrightCaptionMaximize");
                let instance = GetModuleHandleW(std::ptr::null());
                let description = WndClassExW {
                    size: std::mem::size_of::<WndClassExW>() as u32,
                    style: 0,
                    proc_,
                    cls_extra: 0,
                    wnd_extra: 0,
                    instance,
                    icon: std::ptr::null_mut(),
                    cursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW as *const u16),
                    background: std::ptr::null_mut(),
                    menu_name: std::ptr::null(),
                    class_name: class.as_ptr(),
                    icon_small: std::ptr::null_mut(),
                };
                // A second registration (after the child was destroyed) fails harmlessly; creating checks it.
                RegisterClassExW(&description);
                let made = CreateWindowExW(
                    WS_EX_LAYERED | WS_EX_NOREDIRECTIONBITMAP | WS_EX_NOACTIVATE,
                    class.as_ptr(),
                    std::ptr::null(),
                    WS_CHILD | WS_CLIPSIBLINGS,
                    0,
                    0,
                    0,
                    0,
                    parent as Hwnd,
                    std::ptr::null_mut(),
                    instance,
                    std::ptr::null_mut(),
                );
                if made.is_null() {
                    return false;
                }
                // Layered windows take part in hit testing once their attributes are set. It draws nothing.
                SetLayeredWindowAttributes(made, 0, 1, LWA_ALPHA);
                *child = made as isize;
            }
            let [x, y, w, h] = rect;
            let flags = SWP_NOACTIVATE | if w > 0 && h > 0 { SWP_SHOWWINDOW } else { SWP_HIDEWINDOW };
            // HWND_TOP (null): above the web view, which covers the whole window.
            SetWindowPos(*child as Hwnd, std::ptr::null_mut(), x, y, w.max(0), h.max(0), flags) != 0
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_the_apps_own_page_gets_the_camera_without_a_prompt() {
        use super::allow_media;
        assert!(allow_media("http://tauri.localhost/"));
        assert!(allow_media("https://tauri.localhost/index.html"));
        assert!(allow_media("tauri://localhost/"));
        assert_eq!(allow_media("http://localhost:1420/"), cfg!(debug_assertions));
        assert!(!allow_media("https://example.com/"));
        assert!(!allow_media("http://tauri.localhost.example.com/"));
        assert!(!allow_media("http://rwmedia.localhost/x.mp4"));
        assert!(!allow_media(""));
    }

    /// The main window is made by `build` (create: false), from the same config entry Tauri used.
    #[test]
    fn the_main_window_is_left_to_build_with_its_config_unchanged() {
        let conf: serde_json::Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let main = conf["app"]["windows"].as_array().unwrap().iter().find(|w| w["label"] == "main").expect("a main window");
        assert_eq!(main["create"], false, "Tauri would make the window itself, without the camera allowed");
        for (k, v) in [("title", serde_json::json!("Reelwright")), ("decorations", serde_json::json!(false)), ("visible", serde_json::json!(false)), ("width", serde_json::json!(1200)), ("height", serde_json::json!(660))] {
            assert_eq!(main[k], v, "{k}");
        }
    }

    use super::*;

    const LAPTOP: Area = Area { x: 0, y: 0, width: 2560, height: 1528 };

    #[test]
    fn the_first_run_is_proportional_to_the_monitor_and_centred() {
        let p = first_place(LAPTOP, 1.5);
        assert_eq!((p.width, p.height), (2048, 1299));
        assert_eq!((p.x, p.y), (256, 114));
        assert!(!p.maximized);
        // A 4K monitor at 150%: bigger than the old fixed 1200 x 660 (1800 x 990 physical).
        let big = first_place(Area { x: 0, y: 0, width: 3840, height: 2088 }, 1.5);
        assert_eq!((big.width, big.height), (3072, 1775));
        // A small 1366 x 728 work area keeps the minimum size.
        let small = first_place(Area { x: 0, y: 0, width: 1366, height: 728 }, 1.0);
        assert_eq!((small.width, small.height), (1093, 619));
        // Very wide: never wider than 1.9 times its height.
        let wide = first_place(Area { x: -5120, y: 0, width: 5120, height: 1400 }, 1.0);
        assert_eq!((wide.width, wide.height), (2261, 1190));
        assert_eq!(wide.x, -5120 + (5120 - 2261) / 2);
    }

    #[test]
    fn a_saved_place_is_used_while_a_monitor_shows_it_and_its_size_is_kept_sane() {
        let saved = Placement { x: 300, y: 200, width: 1700, height: 1000, maximized: true };
        assert_eq!(opening_place(Some(saved), &[LAPTOP], LAPTOP, 1.5), saved);
        // On a second monitor that is now unplugged: first run's place on the primary.
        let gone = Placement { x: 3000, y: 100, width: 1700, height: 1000, maximized: false };
        assert_eq!(opening_place(Some(gone), &[LAPTOP], LAPTOP, 1.5), first_place(LAPTOP, 1.5));
        // Its title strip only just off the top: not reachable.
        let above = Placement { x: 100, y: -45, width: 1700, height: 1000, maximized: false };
        assert_eq!(opening_place(Some(above), &[LAPTOP], LAPTOP, 1.0), first_place(LAPTOP, 1.0));
        // Smaller than the minimum, or bigger than its monitor: brought between the two.
        let tiny = Placement { x: 10, y: 10, width: 400, height: 300, maximized: false };
        assert_eq!(opening_place(Some(tiny), &[LAPTOP], LAPTOP, 1.5), Placement { width: 1440, height: 900, ..tiny });
        let huge = Placement { x: 10, y: 10, width: 9000, height: 9000, maximized: false };
        assert_eq!(opening_place(Some(huge), &[LAPTOP], LAPTOP, 1.0), Placement { width: 2560, height: 1528, ..huge });
        assert_eq!(opening_place(None, &[LAPTOP], LAPTOP, 1.0), first_place(LAPTOP, 1.0));
    }

    #[test]
    fn the_place_is_kept_beside_the_other_settings() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        std::fs::write(&file, br#"{"library_root":"D:\\Films","check_updates_automatically":false}"#).unwrap();
        assert_eq!(saved(&file), None);
        let place = Placement { x: -1200, y: 40, width: 1600, height: 900, maximized: true };
        save(&file, &place).unwrap();
        assert_eq!(saved(&file), Some(place));
        let all: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(all["library_root"], "D:\\Films");
        assert_eq!(all["check_updates_automatically"], false);
        assert_eq!(all["window"]["maximized"], true);
        // A damaged entry is ignored, not trusted.
        std::fs::write(&file, br#"{"window":{"x":"left"}}"#).unwrap();
        assert_eq!(saved(&file), None);
    }

    /// Codex review of d79eaca (P2): a settings file that cannot be read is
    /// never written over by the window's place (it holds the Library location).
    #[test]
    fn the_place_never_overwrites_a_settings_file_that_cannot_be_read() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        let broken = br#"{"library_root":"D:\Films","window":"#;
        std::fs::write(&file, broken).unwrap();
        assert_eq!(saved(&file), None);
        let place = Placement { x: 0, y: 0, width: 1600, height: 900, maximized: false };
        assert!(save(&file, &place).unwrap_err().contains("could not be read"));
        assert_eq!(std::fs::read(&file).unwrap(), broken);
    }
}
