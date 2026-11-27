//! Win32-OpenSSH can leave the 0.3.1 PowerShell installer and its cmd parent
//! alive after their SSH session ends. New installs have a bounded wait. This
//! migration runs only on a held guard and never deletes a lock or stage.

use crate::ssh;
use std::{sync::OnceLock, time::Duration};

// Restart Manager identifies the holder of one file by PID *and* creation
// FILETIME. Ask for exactly one result; zero, multiple, or an inspection
// error leaves the guard alone. No restart/shutdown API is used.
const FILE_OWNER: &str = r#"
using System;
using System.Runtime.InteropServices;
using System.Text;
public class GuardOwner {
    [StructLayout(LayoutKind.Sequential, CharSet=CharSet.Unicode)]
    struct Info {
        public uint Id, LowTime, HighTime;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst=256)] public string App;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst=64)] public string Service;
        public uint Type, Status, Session, Restartable;
    }
    [DllImport("rstrtmgr.dll", CharSet=CharSet.Unicode)]
    static extern uint RmStartSession(out uint session, uint flags, StringBuilder key);
    [DllImport("rstrtmgr.dll", CharSet=CharSet.Unicode)]
    static extern uint RmRegisterResources(uint session, uint count, string[] files,
        uint apps, IntPtr processes, uint services, IntPtr names);
    [DllImport("rstrtmgr.dll")]
    static extern uint RmGetList(uint session, out uint needed, ref uint count,
        [In, Out] Info[] items, out uint reasons);
    [DllImport("rstrtmgr.dll")] static extern uint RmEndSession(uint session);
    public static long[] ForFile(string path) {
        uint session;
        if (RmStartSession(out session, 0, new StringBuilder(33)) != 0) return null;
        try {
            if (RmRegisterResources(session, 1, new string[]{path}, 0, IntPtr.Zero,
                0, IntPtr.Zero) != 0) return null;
            uint needed, count = 1, reasons;
            Info[] items = new Info[1];
            if (RmGetList(session, out needed, ref count, items, out reasons) != 0 ||
                count != 1) return null;
            return new long[]{items[0].Id, ((long)items[0].HighTime << 32) | items[0].LowTime};
        } finally { RmEndSession(session); }
    }
}
"#;

// The SHA-256 is of the UTF-8 PowerShell body, inside the outer double
// quotes, of remote::INSTALL_SESSION shipped in 0.3.1. Spaces in the
// command-name prefix added by cmd.exe aren't part of that body.
// Opening proc.Handle pins this process before the FILETIME comparison.
// Windows retains its PID until the last handle closes. Kill can therefore
// only act on that same verified process, including if it exits meanwhile.
const INSPECT: &str = r#"
$ErrorActionPreference='Stop';
function Plain($path,$directory) {
    $a=[IO.File]::GetAttributes($path);
    return (([bool]($a -band [IO.FileAttributes]::Directory) -eq $directory) -and
        -not ($a -band [IO.FileAttributes]::ReparsePoint));
};
function ProcessRow($id) {
    Get-CimInstance Win32_Process -Filter ('ProcessId='+[uint32]$id) -ErrorAction Stop;
};
function SameOwner($row) {
    $owner=Invoke-CimMethod -InputObject $row -MethodName GetOwnerSid -ErrorAction Stop;
    return ($owner.ReturnValue -eq 0 -and $owner.Sid -eq $sid);
};
try {
    $root=Join-Path $env:LOCALAPPDATA 'Reelwright'; $worker=$root+'\worker';
    $guard=$root+'\worker.guard'; $lock=$worker+'\install.lock'; $owner=$lock+'\owner';
    if (-not ((Plain $root $true) -and (Plain $worker $true) -and (Plain $guard $false)
        -and (Plain $lock $true) -and (Plain $owner $false))) { return };
    if ((Get-Item -LiteralPath $owner -Force).Length -ne 40) { return };
    $mark=[IO.File]::ReadAllText($owner);
    if ($mark -cnotmatch '\Aguarded ([a-f0-9]{32})\z') { return };
    if (-not (Plain ($worker+'\stage-'+$Matches[1]) $true)) { return };
    Add-Type -TypeDefinition ('__FILE_OWNER__'.Replace('~',[char]34));
    $holder=[GuardOwner]::ForFile($guard);
    if ($null -eq $holder -or $holder.Length -ne 2) { return };
    $proc=[Diagnostics.Process]::GetProcessById($holder[0]); $null=$proc.Handle;
    try {
        if ($proc.StartTime.ToFileTimeUtc() -ne $holder[1]) { return };
        $child=ProcessRow $proc.Id;
        $system=[Environment]::SystemDirectory;
        $ps=$system+'\WindowsPowerShell\v1.0\powershell.exe';
        $sid=[Security.Principal.WindowsIdentity]::GetCurrent().User.Value;
        if (-not $child -or $child.ExecutablePath -ne $ps -or -not (SameOwner $child)) { return };
        $pattern='\Apowershell(?:[.]exe)? +-NoProfile -NonInteractive -Command \x22([^\x22]*)\x22\z';
        if ($child.CommandLine -cnotmatch $pattern) { return };
        $body=$Matches[1]; $bytes=[Text.Encoding]::UTF8.GetBytes($body);
        $sum=[BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash($bytes)).Replace('-','');
        if ($sum -ne '0938826b430882e701122c65e84f0e9ec546c7eb6880d968aff73bbe60b7232e') { return };
        $cmd=ProcessRow $child.ParentProcessId;
        if (-not $cmd -or $cmd.ExecutablePath -ne ($system+'\cmd.exe') -or -not (SameOwner $cmd)
            -or -not $cmd.CreationDate -or $cmd.CreationDate -ge $child.CreationDate
            -or $cmd.ParentProcessId -le 0) { return };
        $prefix='\A\x22?'+[regex]::Escape($cmd.ExecutablePath)+'\x22? +/c +';
        $tail='-NoProfile -NonInteractive -Command '+[char]34+$body+[char]34;
        if ($cmd.CommandLine -notmatch $prefix -or -not ($cmd.CommandLine.EndsWith($tail)
            -or $cmd.CommandLine.EndsWith($tail+[char]34))) { return };
        $ancestor=ProcessRow $cmd.ParentProcessId;
        if ($ancestor -and (-not $ancestor.CreationDate -or $ancestor.CreationDate -le $cmd.CreationDate)) { return };
        $proc.Kill();
        if ($proc.WaitForExit(3000)) { [Console]::Out.WriteLine('rw-orphan-released') };
    } finally { $proc.Dispose() };
} catch { return };
"#;

fn command() -> &'static str {
    static COMMAND: OnceLock<String> = OnceLock::new();
    COMMAND.get_or_init(|| {
        // cmd.exe requires a single line with one outer pair of quotes.
        // Both source strings are fixed in this binary.
        let flatten = |s: &str| s.lines().map(str::trim).collect::<Vec<_>>().join(" ");
        let owner = flatten(FILE_OWNER).replace('"', "~");
        let body = flatten(INSPECT).replace("__FILE_OWNER__", &owner);
        format!("powershell -NoProfile -NonInteractive -Command \"{body}\"")
    })
}

pub(crate) fn release_abandoned(tools: &ssh::Tools, route: &ssh::Route) -> bool {
    let make = || ssh::ssh_command(tools, route, command(), ssh::CONNECT_TIMEOUT_SECS);
    ssh::exchange(&make, &[], Duration::from_secs(18)).is_ok_and(|reply| {
        matches!(reply.stdout.as_slice(), b"rw-orphan-released\r\n" | b"rw-orphan-released\n")
    })
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::{
        fs::{self, OpenOptions},
        os::windows::{fs::OpenOptionsExt, process::CommandExt},
        process::Command,
    };

    #[test]
    fn ordinary_guard_holder_is_identified_and_left_running() {
        let app_data = tempfile::tempdir().unwrap();
        let root = app_data.path().join("Reelwright");
        let worker = root.join("worker");
        let reservation = worker.join("install.lock");
        let token = crate::worker::install_token();
        fs::create_dir_all(&reservation).unwrap();
        fs::create_dir(worker.join(format!("stage-{token}"))).unwrap();
        fs::write(reservation.join("owner"), format!("guarded {token}")).unwrap();
        let _guard = OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(root.join("worker.guard"))
            .unwrap();

        // A silent early refusal isn't proof the correct process was inspected.
        // Print its PID just after the OS file owner + FILETIME checks.
        let instrumented = command().replace(
            "$child=ProcessRow",
            "[Console]::Out.WriteLine(('rw-owner '+$proc.Id)); $child=ProcessRow",
        );
        let mut shell = Command::new("cmd.exe");
        shell.raw_arg(format!("/d /c \"{instrumented}\"")).env("LOCALAPPDATA", app_data.path());
        assert!(instrumented.len() + 12 < 8191);
        // The Windows suite starts several PowerShell processes together.
        // This fixture checks whom the OS identified, regardless of startup latency.
        let (code, stdout, stderr) = match ssh::run_process(shell, &[], Duration::from_secs(90)).unwrap() {
            ssh::Ran::Exited(result) => result,
            ssh::Ran::TimedOut(stderr) => panic!(
                "fixture timed out after 90 s: {}",
                String::from_utf8_lossy(&stderr.unwrap_or_default())
            ),
        };
        assert_eq!(code, Some(0), "{}", String::from_utf8_lossy(&stderr));
        assert_eq!(String::from_utf8_lossy(&stdout).trim(), format!("rw-owner {}", std::process::id()),
            "{}", String::from_utf8_lossy(&stderr));
    }
}
