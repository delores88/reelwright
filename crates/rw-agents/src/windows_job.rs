// Adapted from CodaClauda; see PROVENANCE.md and LICENSE-CODACLAUDA.
use anyhow::{Context, Result, bail};
use std::{collections::BTreeMap, ffi::OsString, fs::File, path::Path};
use std::{
    ffi::c_void,
    mem::{size_of, size_of_val, zeroed},
    os::windows::{ffi::OsStrExt, io::FromRawHandle},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    Security::SECURITY_ATTRIBUTES,
    System::{JobObjects::*, Pipes::CreatePipe, Threading::*},
};

struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}
impl Handle {
    fn file(mut self) -> File {
        let raw = self.0;
        self.0 = null_mut();
        unsafe { File::from_raw_handle(raw) }
    }
}

/// A provider process contained in its own kill-on-close job object.
pub struct OwnedProcess {
    process: Handle,
    job: Handle,
    pub stdin: Option<File>,
    pub stdout: Option<File>,
    pub stderr: Option<File>,
}
// Plain owned kernel handles; moving them between threads is sound.
unsafe impl Send for OwnedProcess {}
impl OwnedProcess {
    pub fn spawn(
        exe: &Path,
        args: &[OsString],
        cwd: &Path,
        env: &BTreeMap<OsString, OsString>,
    ) -> Result<Self> {
        Self::spawn_in_job(exe, args, cwd, env, false)
    }
    /// As `spawn`, but what the process starts leaves the job: a sign-in's browser
    /// stays open when the sign-in program is stopped (crate::login).
    pub fn spawn_releasing_children(
        exe: &Path,
        args: &[OsString],
        cwd: &Path,
        env: &BTreeMap<OsString, OsString>,
    ) -> Result<Self> {
        Self::spawn_in_job(exe, args, cwd, env, true)
    }
    fn spawn_in_job(
        exe: &Path,
        args: &[OsString],
        cwd: &Path,
        env: &BTreeMap<OsString, OsString>,
        release_children: bool,
    ) -> Result<Self> {
        unsafe {
            let job = Handle(CreateJobObjectW(null(), null()));
            if job.0.is_null() {
                return Err(std::io::Error::last_os_error()).context("create owned process job");
            }
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
                | if release_children { JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK } else { 0 };
            if SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&limits as *const _) as *const c_void,
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            ) == 0
            {
                return Err(std::io::Error::last_os_error()).context("set process containment");
            }
            let (stdin_read, stdin_write) = pipe()?;
            let (stdout_read, stdout_write) = pipe()?;
            let (stderr_read, stderr_write) = pipe()?;
            for handle in [&stdin_write, &stdout_read, &stderr_read] {
                if SetHandleInformation(handle.0, HANDLE_FLAG_INHERIT, 0) == 0 {
                    return Err(std::io::Error::last_os_error())
                        .context("protect parent pipe handle");
                }
            }
            let mut attribute_size = 0;
            InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut attribute_size);
            // usize storage provides the alignment required by the Win32 opaque structure.
            let mut attribute_storage = vec![0usize; attribute_size.div_ceil(size_of::<usize>())];
            let attributes = attribute_storage.as_mut_ptr().cast();
            if InitializeProcThreadAttributeList(attributes, 1, 0, &mut attribute_size) == 0 {
                return Err(std::io::Error::last_os_error())
                    .context("initialize inherited-handle list");
            }
            struct Attributes(LPPROC_THREAD_ATTRIBUTE_LIST);
            impl Drop for Attributes {
                fn drop(&mut self) {
                    unsafe {
                        DeleteProcThreadAttributeList(self.0);
                    }
                }
            }
            let attributes = Attributes(attributes);
            let mut handles = [stdin_read.0, stdout_write.0, stderr_write.0];
            if UpdateProcThreadAttribute(
                attributes.0,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                handles.as_mut_ptr().cast(),
                size_of_val(&handles),
                null_mut(),
                null(),
            ) == 0
            {
                return Err(std::io::Error::last_os_error()).context("restrict inherited handles");
            }
            let mut startup: STARTUPINFOEXW = zeroed();
            startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
            startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
            startup.StartupInfo.hStdInput = stdin_read.0;
            startup.StartupInfo.hStdOutput = stdout_write.0;
            startup.StartupInfo.hStdError = stderr_write.0;
            startup.lpAttributeList = attributes.0;
            let application = wide(exe.as_os_str());
            let directory = wide(cwd.as_os_str());
            let mut command = command_line(exe.as_os_str(), args)?;
            let mut environment: Vec<u16> = Vec::new();
            let mut env_sorted: Vec<_> = env.iter().collect();
            env_sorted.sort_by_key(|(key, _)| key.to_string_lossy().to_ascii_uppercase());
            for (key, value) in env_sorted {
                environment.extend(key.encode_wide());
                environment.push(b'=' as u16);
                environment.extend(value.encode_wide());
                environment.push(0);
            }
            environment.push(0);
            let mut info: PROCESS_INFORMATION = zeroed();
            let created = CreateProcessW(
                application.as_ptr(),
                command.as_mut_ptr(),
                null(),
                null(),
                1,
                CREATE_SUSPENDED
                    | CREATE_NO_WINDOW
                    | CREATE_UNICODE_ENVIRONMENT
                    | EXTENDED_STARTUPINFO_PRESENT,
                environment.as_ptr().cast(),
                directory.as_ptr(),
                &startup.StartupInfo,
                &mut info,
            );
            if created == 0 {
                return Err(std::io::Error::last_os_error()).context("launch provider executable");
            }
            let process = Handle(info.hProcess);
            let main_thread = Handle(info.hThread);
            if AssignProcessToJobObject(job.0, process.0) == 0 {
                let error = std::io::Error::last_os_error();
                TerminateProcess(process.0, 1);
                return Err(error).context("contain suspended provider process; launch refused");
            }
            if ResumeThread(main_thread.0) == u32::MAX {
                return Err(std::io::Error::last_os_error())
                    .context("resume contained provider process");
            }
            Ok(Self {
                process,
                job,
                stdin: Some(stdin_write.file()),
                stdout: Some(stdout_read.file()),
                stderr: Some(stderr_read.file()),
            })
        }
    }
    pub fn try_wait(&mut self) -> Result<Option<i32>> {
        unsafe {
            match WaitForSingleObject(self.process.0, 0) {
                WAIT_TIMEOUT => Ok(None),
                WAIT_OBJECT_0 => {
                    let mut code = 0;
                    if GetExitCodeProcess(self.process.0, &mut code) == 0 {
                        return Err(std::io::Error::last_os_error())
                            .context("read owned process result");
                    }
                    Ok(Some(code as i32))
                }
                _ => Err(std::io::Error::last_os_error()).context("wait for owned process"),
            }
        }
    }
    pub fn idle(&self) -> Result<bool> {
        unsafe {
            let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = zeroed();
            if QueryInformationJobObject(
                self.job.0,
                JobObjectBasicAccountingInformation,
                (&mut info as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                size_of_val(&info) as u32,
                null_mut(),
            ) == 0
            {
                return Err(std::io::Error::last_os_error()).context("inspect owned request job");
            }
            Ok(info.ActiveProcesses == 0)
        }
    }
    pub fn terminate(&mut self) -> Result<()> {
        unsafe {
            if TerminateJobObject(self.job.0, 1) == 0 {
                return Err(std::io::Error::last_os_error()).context("stop owned request job");
            }
        }
        Ok(())
    }
}
/// A provider process on its own pseudo-console (an invisible terminal), in a kill-on-close job.
/// Used to run Claude Code interactively with Remote Control on, so a film chat is live on the
/// user's phone (0.5.2). Write keystrokes to `input`; `output` carries the terminal's screen bytes
/// and must be drained continuously.
pub struct OwnedPty {
    process: Handle,
    job: Handle,
    console: windows_sys::Win32::System::Console::HPCON,
    pub input: Option<File>,
    pub output: Option<File>,
}
// Plain owned kernel handles; moving them between threads is sound.
unsafe impl Send for OwnedPty {}
impl OwnedPty {
    pub fn spawn(
        exe: &Path,
        args: &[OsString],
        cwd: &Path,
        env: &BTreeMap<OsString, OsString>,
        cols: i16,
        rows: i16,
    ) -> Result<Self> {
        use windows_sys::Win32::System::Console::{COORD, CreatePseudoConsole};
        unsafe {
            let job = Handle(CreateJobObjectW(null(), null()));
            if job.0.is_null() {
                return Err(std::io::Error::last_os_error()).context("create owned terminal job");
            }
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&limits as *const _) as *const c_void,
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            ) == 0
            {
                return Err(std::io::Error::last_os_error()).context("set terminal containment");
            }
            let (in_read, in_write) = pipe()?;
            let (out_read, out_write) = pipe()?;
            let mut console = 0;
            let hr = CreatePseudoConsole(COORD { X: cols, Y: rows }, in_read.0, out_write.0, 0, &mut console);
            if hr != 0 {
                bail!("create pseudo-console (HRESULT {hr:#x})");
            }
            // The pseudo-console holds its own copies of its ends.
            drop(in_read);
            drop(out_write);
            let mut attribute_size = 0;
            InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut attribute_size);
            let mut attribute_storage = vec![0usize; attribute_size.div_ceil(size_of::<usize>())];
            let attributes = attribute_storage.as_mut_ptr().cast();
            if InitializeProcThreadAttributeList(attributes, 1, 0, &mut attribute_size) == 0 {
                close_pty(console);
                return Err(std::io::Error::last_os_error()).context("initialize terminal attributes");
            }
            struct Attributes(LPPROC_THREAD_ATTRIBUTE_LIST);
            impl Drop for Attributes {
                fn drop(&mut self) {
                    unsafe {
                        DeleteProcThreadAttributeList(self.0);
                    }
                }
            }
            let attributes = Attributes(attributes);
            if UpdateProcThreadAttribute(
                attributes.0,
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                console as *const c_void,
                size_of::<windows_sys::Win32::System::Console::HPCON>(),
                null_mut(),
                null(),
            ) == 0
            {
                close_pty(console);
                return Err(std::io::Error::last_os_error()).context("attach pseudo-console");
            }
            let mut startup: STARTUPINFOEXW = zeroed();
            startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
            // No inherited standard handles: the child talks only to its pseudo-console.
            startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
            startup.lpAttributeList = attributes.0;
            let application = wide(exe.as_os_str());
            let directory = wide(cwd.as_os_str());
            let mut command = command_line(exe.as_os_str(), args)?;
            let mut environment: Vec<u16> = Vec::new();
            let mut env_sorted: Vec<_> = env.iter().collect();
            env_sorted.sort_by_key(|(key, _)| key.to_string_lossy().to_ascii_uppercase());
            for (key, value) in env_sorted {
                environment.extend(key.encode_wide());
                environment.push(b'=' as u16);
                environment.extend(value.encode_wide());
                environment.push(0);
            }
            environment.push(0);
            let mut info: PROCESS_INFORMATION = zeroed();
            let created = CreateProcessW(
                application.as_ptr(),
                command.as_mut_ptr(),
                null(),
                null(),
                0,
                CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT,
                environment.as_ptr().cast(),
                directory.as_ptr(),
                &startup.StartupInfo,
                &mut info,
            );
            if created == 0 {
                let e = std::io::Error::last_os_error();
                close_pty(console);
                return Err(e).context("launch provider executable on its terminal");
            }
            let process = Handle(info.hProcess);
            let main_thread = Handle(info.hThread);
            if AssignProcessToJobObject(job.0, process.0) == 0 {
                let error = std::io::Error::last_os_error();
                TerminateProcess(process.0, 1);
                close_pty(console);
                return Err(error).context("contain suspended terminal process; launch refused");
            }
            if ResumeThread(main_thread.0) == u32::MAX {
                close_pty(console);
                return Err(std::io::Error::last_os_error()).context("resume terminal process");
            }
            Ok(Self { process, job, console, input: Some(in_write.file()), output: Some(out_read.file()) })
        }
    }
    pub fn try_wait(&mut self) -> Result<Option<i32>> {
        unsafe {
            match WaitForSingleObject(self.process.0, 0) {
                WAIT_TIMEOUT => Ok(None),
                WAIT_OBJECT_0 => {
                    let mut code = 0;
                    if GetExitCodeProcess(self.process.0, &mut code) == 0 {
                        return Err(std::io::Error::last_os_error()).context("read terminal process result");
                    }
                    Ok(Some(code as i32))
                }
                _ => Err(std::io::Error::last_os_error()).context("wait for terminal process"),
            }
        }
    }
    pub fn terminate(&mut self) -> Result<()> {
        unsafe {
            if TerminateJobObject(self.job.0, 1) == 0 {
                return Err(std::io::Error::last_os_error()).context("stop terminal job");
            }
        }
        Ok(())
    }
}
impl Drop for OwnedPty {
    fn drop(&mut self) {
        unsafe {
            TerminateJobObject(self.job.0, 1);
            close_pty(self.console);
        }
    }
}
unsafe fn close_pty(console: windows_sys::Win32::System::Console::HPCON) {
    if console != 0 {
        unsafe { windows_sys::Win32::System::Console::ClosePseudoConsole(console) };
    }
}

fn pipe() -> Result<(Handle, Handle)> {
    unsafe {
        let mut attrs = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: null_mut(),
            bInheritHandle: 1,
        };
        let mut read = null_mut();
        let mut write = null_mut();
        if CreatePipe(&mut read, &mut write, &mut attrs, 0) == 0 {
            return Err(std::io::Error::last_os_error()).context("create provider pipe");
        }
        Ok((Handle(read), Handle(write)))
    }
}
fn wide(value: &std::ffi::OsStr) -> Vec<u16> {
    value.encode_wide().chain(Some(0)).collect()
}

// CRT quoting, passed directly to CreateProcessW; never through PowerShell/cmd.
fn quote(value: &std::ffi::OsStr, out: &mut Vec<u16>) -> Result<()> {
    out.push(b'"' as u16);
    let mut slashes = 0;
    for ch in value.encode_wide() {
        if ch == 0 {
            bail!("NUL in process argument");
        }
        if ch == b'\\' as u16 {
            slashes += 1;
            continue;
        }
        if ch == b'"' as u16 {
            out.extend(std::iter::repeat_n(b'\\' as u16, slashes * 2 + 1));
        } else {
            out.extend(std::iter::repeat_n(b'\\' as u16, slashes));
        }
        slashes = 0;
        out.push(ch);
    }
    out.extend(std::iter::repeat_n(b'\\' as u16, slashes * 2));
    out.push(b'"' as u16);
    Ok(())
}
fn command_line(exe: &std::ffi::OsStr, args: &[OsString]) -> Result<Vec<u16>> {
    let mut out = Vec::new();
    quote(exe, &mut out)?;
    for arg in args {
        out.push(b' ' as u16);
        quote(arg, &mut out)?;
    }
    if out.len() >= 32766 {
        bail!("provider argument vector exceeds Windows command-line limit");
    }
    out.push(0);
    Ok(out)
}
