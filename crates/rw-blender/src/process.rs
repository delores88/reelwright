//! Put Blender in a kill-on-close job at process creation. Even a hard kill
//! of the driver cannot race a later AssignProcessToJobObject call.
use std::ffi::{OsStr, OsString};
use std::io;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::*,
    System::{JobObjects::*, Threading::*},
};

fn wide(value: &OsStr) -> io::Result<Vec<u16>> {
    let text: Vec<u16> = value.encode_wide().collect();
    if text.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "embedded NUL in process argument",
        ));
    }
    Ok(text)
}

// Microsoft CRT argv rules. Quote every argument, escaping trailing slashes
// and any slash runs immediately before an embedded double quote.
fn append_arg(out: &mut Vec<u16>, arg: &OsStr) -> io::Result<()> {
    out.push(34);
    let mut slashes = 0;
    for ch in wide(arg)? {
        if ch == 92 {
            slashes += 1;
            continue;
        }
        let count = if ch == 34 { slashes * 2 + 1 } else { slashes };
        out.extend(std::iter::repeat_n(92, count));
        out.push(ch);
        slashes = 0;
    }
    out.extend(std::iter::repeat_n(92, slashes * 2));
    out.push(34);
    Ok(())
}

pub(crate) struct Process {
    process: OwnedHandle,
    _job: OwnedHandle,
}

fn checked(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

impl Process {
    pub(crate) fn spawn(exe: &Path, args: &[OsString], cwd: &Path) -> io::Result<Self> {
        let mut line = Vec::new();
        append_arg(&mut line, exe.as_os_str())?;
        for arg in args {
            line.push(32);
            append_arg(&mut line, arg)?;
        }
        line.push(0);
        let mut exe_name = wide(exe.as_os_str())?;
        exe_name.push(0);
        let mut directory = wide(cwd.as_os_str())?;
        directory.push(0);
        // All pointer-backed buffers remain live through CreateProcessW.
        // OwnedHandle and the attribute-list destructor close all error paths.
        unsafe {
            let raw_job = CreateJobObjectW(null(), null());
            if raw_job.is_null() {
                return Err(io::Error::last_os_error());
            }
            let job = OwnedHandle::from_raw_handle(raw_job);
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            checked(SetInformationJobObject(
                raw_job,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            ))?;

            let mut byte_len = 0;
            InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut byte_len);
            if byte_len == 0 {
                return Err(io::Error::last_os_error());
            }
            let mut storage = vec![0usize; byte_len.div_ceil(size_of::<usize>())];
            let list = storage.as_mut_ptr().cast();
            checked(InitializeProcThreadAttributeList(list, 1, 0, &mut byte_len))?;
            struct Attributes(LPPROC_THREAD_ATTRIBUTE_LIST);
            impl Drop for Attributes {
                fn drop(&mut self) {
                    unsafe { DeleteProcThreadAttributeList(self.0) };
                }
            }
            let attributes = Attributes(list);
            checked(UpdateProcThreadAttribute(
                attributes.0,
                0,
                PROC_THREAD_ATTRIBUTE_JOB_LIST as usize,
                (&raw const raw_job).cast(),
                size_of_val(&raw_job),
                null_mut(),
                null(),
            ))?;
            let mut startup = STARTUPINFOEXW::default();
            startup.StartupInfo.cb = size_of_val(&startup) as u32;
            startup.lpAttributeList = attributes.0;
            let mut info = PROCESS_INFORMATION::default();
            checked(CreateProcessW(
                exe_name.as_ptr(),
                line.as_mut_ptr(),
                null(),
                null(),
                0,
                CREATE_NO_WINDOW | EXTENDED_STARTUPINFO_PRESENT,
                null(),
                directory.as_ptr(),
                &startup.StartupInfo,
                &mut info,
            ))?;
            drop(OwnedHandle::from_raw_handle(info.hThread));
            Ok(Self {
                process: OwnedHandle::from_raw_handle(info.hProcess),
                _job: job,
            })
        }
    }

    pub(crate) fn status(&self, wait_ms: u32) -> io::Result<Option<u32>> {
        unsafe {
            match WaitForSingleObject(self.process.as_raw_handle(), wait_ms) {
                WAIT_OBJECT_0 => {
                    let mut code = 0;
                    checked(GetExitCodeProcess(self.process.as_raw_handle(), &mut code))?;
                    Ok(Some(code))
                }
                WAIT_TIMEOUT => Ok(None),
                _ => Err(io::Error::last_os_error()),
            }
        }
    }

    pub(crate) fn cancel(&self) -> io::Result<()> {
        unsafe {
            checked(TerminateJobObject(self._job.as_raw_handle(), 130))?;
        }
        self.status(INFINITE)?;
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quotes_arguments_with_windows_paths_and_literal_quotes() {
        let mut out = Vec::new();
        append_arg(&mut out, OsStr::new("a b\\\"c\\")).unwrap();
        assert_eq!(String::from_utf16(&out).unwrap(), "\"a b\\\\\\\"c\\\\\"");
    }
    #[test]
    fn supervised_windows_process_propagates_exit_code() {
        let cwd = std::env::current_dir().unwrap();
        let exe = Path::new(&std::env::var_os("SystemRoot").unwrap()).join("System32/whoami.exe");
        let child = Process::spawn(&exe, &[], &cwd).unwrap();
        assert_eq!(child.status(10_000).unwrap(), Some(0));
    }
}
