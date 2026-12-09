//! Windows' own privacy switches for the camera and the microphone, read (never written) from
//! where Settings keeps them (`CapabilityAccessManager\ConsentStore`), so the Recorder can say
//! which switch is off and where to turn it on. Reelwright never changes them.

use serde::Serialize;

/// Whether Windows lets Reelwright use a device.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    Allowed,
    /// Settings > Privacy & security > Camera (or Microphone): "Camera access" is off for the whole PC.
    OffForDevice,
    /// "Let apps access your camera" is off.
    OffForApps,
    /// "Let desktop apps access your camera" is off.
    OffForDesktopApps,
}

/// The camera's and the microphone's switches, with what to say about each.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct Privacy {
    pub camera: Access,
    pub microphone: Access,
}

/// Which device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Device {
    Camera,
    Microphone,
}

impl Device {
    fn key(self) -> &'static str {
        match self {
            Device::Camera => "webcam",
            Device::Microphone => "microphone",
        }
    }
    /// The Settings page that has its switches.
    pub fn settings_page(self) -> &'static str {
        match self {
            Device::Camera => "ms-settings:privacy-webcam",
            Device::Microphone => "ms-settings:privacy-microphone",
        }
    }
}

/// What the three switches say, as Settings keeps them ("Allow", "Deny", or not set = allowed).
pub fn access(device_wide: Option<&str>, apps: Option<&str>, desktop_apps: Option<&str>) -> Access {
    let off = |v: Option<&str>| v.is_some_and(|v| v.eq_ignore_ascii_case("deny"));
    if off(device_wide) {
        Access::OffForDevice
    } else if off(apps) {
        Access::OffForApps
    } else if off(desktop_apps) {
        Access::OffForDesktopApps
    } else {
        Access::Allowed
    }
}

/// What happened and what to do, in the Recorder's words, for a device Windows keeps from Reelwright.
pub fn words(device: Device, access: Access) -> Option<(String, String)> {
    let (thing, page) = match device {
        Device::Camera => ("camera", "Camera"),
        Device::Microphone => ("microphone", "Microphone"),
    };
    let switch = match access {
        Access::Allowed => return None,
        Access::OffForDevice => format!("{page} access"),
        Access::OffForApps => format!("Let apps access your {thing}"),
        Access::OffForDesktopApps => format!("Let desktop apps access your {thing}"),
    };
    Some((
        format!("Windows' privacy settings are keeping the {thing} from Reelwright: \"{switch}\" is off."),
        format!("Turn on \"{switch}\" in Windows Settings > Privacy & security > {page}, then try again. Reelwright doesn't change that setting itself."),
    ))
}

const STORE: &str = r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore";

#[cfg(windows)]
fn read(machine: bool, sub: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (key, value) = (wide(sub), wide("Value"));
    let mut buf = [0u16; 64];
    let mut len = (buf.len() * 2) as u32;
    // SAFETY: the key and value names are NUL-terminated, buf holds len bytes, nothing else is written.
    let status = unsafe {
        RegGetValueW(if machine { HKEY_LOCAL_MACHINE } else { HKEY_CURRENT_USER }, key.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut len)
    };
    if status != 0 {
        return None;
    }
    let chars = (len as usize / 2).min(buf.len());
    Some(String::from_utf16_lossy(&buf[..chars]).trim_end_matches('\0').to_owned())
}
#[cfg(not(windows))]
fn read(_machine: bool, _sub: &str) -> Option<String> {
    None
}

fn device(d: Device) -> Access {
    let base = format!(r"{STORE}\{}", d.key());
    access(read(true, &base).as_deref(), read(false, &base).as_deref(), read(false, &format!(r"{base}\NonPackaged")).as_deref())
}

/// The switches as Windows has them now.
pub fn now() -> Privacy {
    Privacy { camera: device(Device::Camera), microphone: device(Device::Microphone) }
}

/// Open the Settings page with a device's switches, on the user's click. Nothing is changed there.
pub fn open_settings(d: Device) -> std::io::Result<()> {
    let mut c = std::process::Command::new("explorer.exe");
    c.arg(d.settings_page());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    c.spawn().map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_switch_that_is_off_is_named_the_device_wide_one_first() {
        assert_eq!(access(None, None, None), Access::Allowed);
        assert_eq!(access(Some("Allow"), Some("Allow"), Some("Allow")), Access::Allowed);
        assert_eq!(access(Some("Deny"), Some("Deny"), Some("Deny")), Access::OffForDevice);
        assert_eq!(access(Some("Allow"), Some("Deny"), None), Access::OffForApps);
        assert_eq!(access(None, Some("Allow"), Some("Deny")), Access::OffForDesktopApps);
        assert_eq!(access(None, Some("Prompt"), None), Access::Allowed, "anything but Deny is not a block");
    }

    #[test]
    fn the_words_say_which_switch_and_where_and_that_reelwright_leaves_it() {
        assert_eq!(words(Device::Camera, Access::Allowed), None);
        let (what, fix) = words(Device::Camera, Access::OffForDesktopApps).unwrap();
        assert_eq!(what, "Windows' privacy settings are keeping the camera from Reelwright: \"Let desktop apps access your camera\" is off.");
        assert!(fix.starts_with("Turn on \"Let desktop apps access your camera\" in Windows Settings > Privacy & security > Camera"), "{fix}");
        assert!(fix.ends_with("Reelwright doesn't change that setting itself."));
        let (what, _) = words(Device::Microphone, Access::OffForDevice).unwrap();
        assert!(what.contains("\"Microphone access\" is off"), "{what}");
        assert_eq!(Device::Camera.settings_page(), "ms-settings:privacy-webcam");
    }

    /// The switches on this PC are read without error (whatever they are).
    #[test]
    fn this_pcs_switches_can_be_read() {
        let p = now();
        assert!(matches!(p.camera, Access::Allowed | Access::OffForDevice | Access::OffForApps | Access::OffForDesktopApps));
    }
}
