//! Every command line Reelwright ever asks a helper's shell to run.
//!
//! They are constants on purpose. OpenSSH hands the final argument of a dial
//! to the helper's configured shell, which parses it by its own rules, so
//! quoting on this computer makes nothing safe on that one. Nothing is
//! therefore ever spliced into these strings: a path, a job id, an argument,
//! a file name, a hash or an install token travels as data on stdin
//! (`protocol.rs`, and the install steps below) or as an SFTP path
//! (`transfer.rs`), never through the shell. `ssh::ssh_command` takes a
//! `&'static str`, so the compiler holds that line.
//!
//! The commands are written for the Windows Command Prompt, the default SSH
//! shell on Windows. `probe.rs` checks the shell first and refuses anything
//! else with one fix, rather than guessing at another shell's rules.
//!
//! **Installing, repairing and removing the worker** rest on two files that
//! are only ever used as locks the operating system itself holds:
//!
//! - **`install.guard`**: whoever has it open exclusively is the one install,
//!   repair or removal in progress. It is held by a live process for the
//!   whole operation, and Windows releases it the instant that process ends,
//!   however it ends. There is no owner file, no age check and no takeover:
//!   nothing is ever decided from a path and then acted on later.
//! - **`gate`**: every worker process holds it open, shared, for its whole
//!   life (`rw-worker`). Removal opens it exclusively first. That open only
//!   succeeds when no worker process exists, and while it is held none can
//!   start. So removal proves the worker idle and closes admission before
//!   it deletes anything, and a removal that is refused has changed nothing.
//!
//! Every step validates the whole destination before its first write: the
//! Reelwright folder, the worker folder, the staging folder and its file,
//! the temporary program, the program, the jobs folder and both lock files
//! must each be an ordinary folder or file where they exist.

/// Under cmd.exe this prints `rw-shell Windows_NT`. PowerShell and POSIX
/// shells print the variable name unexpanded.
pub const SHELL_PROBE: &str = "echo rw-shell %OS%";
pub const SHELL_PROBE_CMD: &str = "rw-shell Windows_NT";
/// Windows version line, then the computer's own name.
pub const WINDOWS_FACTS: &str = "ver & hostname";
/// Tells a Windows PC whose SSH shell is not cmd.exe from another system:
/// `cmd.exe` runs from PowerShell too and does not exist elsewhere.
pub const WINDOWS_CHECK: &str = "cmd.exe /d /c ver";
pub const UNIX_CHECK: &str = "uname -s";

/// The GPU query, for a helper that has no worker yet.
pub const GPU_QUERY: &str = "nvidia-smi --query-gpu=index,name,memory.total,memory.used,driver_version,utilization.gpu,temperature.gpu --format=csv,noheader,nounits";

/// The one worker entry command. The request is a JSON line on stdin.
pub const WORKER_RPC: &str = r#""%LOCALAPPDATA%\Reelwright\worker\rw-worker.exe" rpc"#;

/// Builds one install step: the shared opening (read the token, name the
/// paths, refuse links), then the step's own script. The whole script sits
/// inside one pair of double quotes for cmd.exe and contains none itself.
macro_rules! install_steps {
    ($($body:expr),+) => {
        concat!(
            "powershell -NoProfile -NonInteractive -Command \"",
            "$ErrorActionPreference='Stop'; function Say($m){[Console]::Out.WriteLine($m); [Console]::Out.Flush()}; ",
            "$t=[Console]::In.ReadLine(); if($t -notmatch '^[0-9a-f]{32}$'){Say 'rw-refused request'; return}; ",
            "$r=Join-Path $env:LOCALAPPDATA 'Reelwright'; $d=Join-Path $r 'worker'; $k=Join-Path $d 'install.guard'; $q=Join-Path $d 'gate'; ",
            "$g=Join-Path $d ('stage-'+$t); $s=Join-Path $g 'rw-worker.exe'; $x=Join-Path $d ('rw-worker.'+$t+'.tmp.exe'); $e=Join-Path $d 'rw-worker.exe'; ",
            // Folders, then files: each must be ordinary where it exists.
            "function Linked($p,$dir){$i=Get-Item -LiteralPath $p -Force -ErrorAction SilentlyContinue; return [bool]($i -and (($i.Attributes -band [IO.FileAttributes]::ReparsePoint) -or ($i.PSIsContainer -ne $dir)))}; ",
            "function Unsafe(){foreach($p in @($r,$d,$g,(Join-Path $d 'jobs'))){if(Linked $p $true){return $true}}; foreach($p in @($k,$q,$s,$x,$e)){if(Linked $p $false){return $true}}; return $false}; ",
            "if(Unsafe){Say 'rw-refused reparse'; return}; ",
            // Delete without ever following a link: a link is removed as a
            // link, and only an ordinary folder is entered.
            "function Wipe($p){$i=Get-Item -LiteralPath $p -Force; if($i.PSIsContainer -and -not ($i.Attributes -band [IO.FileAttributes]::ReparsePoint)){foreach($c in @(Get-ChildItem -LiteralPath $p -Force)){Wipe $c.FullName}; [IO.Directory]::Delete($p,$false)}elseif($i.PSIsContainer){[IO.Directory]::Delete($p,$false)}else{[IO.File]::Delete($p)}}; ",
            $($body),+,
            "\""
        )
    };
}

/// One install or repair, as one session that stays open. Stdin: the
/// installation's token; then, when the upload is done, the expected
/// SHA-256; then `end` (or the session simply closing).
///
/// The session validates the destination, opens `install.guard` exclusively
/// and keeps it open until it ends. It clears staging left by installs that
/// died, creates this installation's own staging folder, and prints
/// `rw-lock-acquired` (or `rw-lock-held`, or `rw-refused <reason>`). For
/// each hash line it re-validates, reads the staged file once, hashes those
/// bytes and writes those same bytes into place, printing `rw-promoted
/// <sha256>` or `rw-refused <reason>`. When it ends, for any reason, its
/// staging is removed and the guard is released; if its process is killed
/// instead, Windows releases the guard and the next session clears up.
pub const INSTALL_SESSION: &str = install_steps!(
    "New-Item -ItemType Directory -Force -Path $d | Out-Null; ",
    "try{$kh=[IO.File]::Open($k,'OpenOrCreate','ReadWrite','None')}catch{Say 'rw-lock-held'; return}; ",
    "try{",
    "if(-not (Test-Path -LiteralPath $q)){[IO.File]::WriteAllBytes($q,(New-Object byte[] 0))}; ",
    "foreach($z in @(Get-ChildItem -LiteralPath $d -Force | Where-Object { $_.Name -like 'stage-*' -or $_.Name -like 'rw-worker.*.tmp.exe' })){Wipe $z.FullName}; ",
    "New-Item -ItemType Directory -Path $g | Out-Null; ",
    "Say 'rw-lock-acquired'; ",
    "while(($c=[Console]::In.ReadLine()) -ne $null){",
    "if($c -eq 'end'){break}; ",
    "if($c -notmatch '^[0-9a-f]{64}$'){Say 'rw-refused request'; continue}; ",
    "if(Unsafe){Say 'rw-refused reparse'; continue}; ",
    "try{$b=[IO.File]::ReadAllBytes($s)}catch{Say 'rw-refused missing'; continue}; ",
    "$h=-join([Security.Cryptography.SHA256]::Create().ComputeHash($b) | ForEach-Object { $_.ToString('x2') }); ",
    "if($h -ne $c){Say 'rw-refused mismatch'; continue}; ",
    "try{[IO.File]::WriteAllBytes($x,$b); Move-Item -LiteralPath $x -Destination $e -Force; Say ('rw-promoted ' + $h)}catch{Remove-Item -LiteralPath $x -Force -ErrorAction SilentlyContinue; Say 'rw-refused busy'}",
    "}",
    "}finally{try{if(Test-Path -LiteralPath $g){Wipe $g}}catch{}; $kh.Close()}; ",
    "Say 'rw-lock-released'"
);
/// Remove the worker. Stdin: a token. One process, holding both locks: the
/// install guard (no install or repair is in progress, and none can begin)
/// and then the gate (no worker process exists, and none can start). Only
/// with both held is anything deleted; if either is refused, nothing has
/// been touched. A link met while deleting is removed as a link. Prints
/// `rw-worker-removed`, `rw-worker-present` (a worker is running, or a file
/// is in use), `rw-lock-held` or `rw-refused <reason>`.
pub const WORKER_REMOVE: &str = install_steps!(
    "if(-not (Test-Path -LiteralPath $d)){Say 'rw-worker-removed'; return}; ",
    "try{$kh=[IO.File]::Open($k,'OpenOrCreate','ReadWrite','None')}catch{Say 'rw-lock-held'; return}; ",
    "try{$qh=[IO.File]::Open($q,'OpenOrCreate','ReadWrite','None')}catch{$kh.Close(); Say 'rw-worker-present'; return}; ",
    "try{foreach($c in @(Get-ChildItem -LiteralPath $d -Force | Where-Object { $_.FullName -ne $k -and $_.FullName -ne $q })){Wipe $c.FullName}}catch{$qh.Close(); $kh.Close(); Say 'rw-worker-present'; return}; ",
    "$qh.Close(); $kh.Close(); [IO.File]::Delete($q); [IO.File]::Delete($k); [IO.Directory]::Delete($d,$false); ",
    "if(-not @(Get-ChildItem -LiteralPath $r -Force)){[IO.Directory]::Delete($r,$false)}; ",
    "Say 'rw-worker-removed'"
);

pub const INSTALL_LOCK_ACQUIRED: &str = "rw-lock-acquired";
pub const INSTALL_LOCK_HELD: &str = "rw-lock-held";
pub const INSTALL_LOCK_RELEASED: &str = "rw-lock-released";
pub const WORKER_PROMOTED: &str = "rw-promoted ";
pub const WORKER_REFUSED: &str = "rw-refused ";
pub const WORKER_REMOVED: &str = "rw-worker-removed";
/// The two lock files in the worker folder. See the top of this file.
pub const INSTALL_GUARD: &str = "install.guard";
pub const WORKER_GATE: &str = "gate";

/// The same worker folder as the SFTP server sees it: relative to the
/// account's home folder, where `%LOCALAPPDATA%` is on every standard Windows
/// account. Installation proves the two are the same place: the program
/// uploaded through this path is hashed through the shell's path.
pub const SFTP_WORKER_DIR: &str = "AppData/Local/Reelwright/worker";
/// The staged program's name inside an installation's own staging folder.
pub const STAGED_PROGRAM: &str = "rw-worker.exe";
/// An installation's staging folder, for its token.
pub fn staging_folder(token: &str) -> String {
    format!("stage-{token}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_commands_take_no_input_on_the_command_line() {
        for command in [INSTALL_SESSION, WORKER_REMOVE] {
            // One quoted script, no placeholder, no cmd variable, and every
            // path under the one folder, named through one variable.
            assert_eq!(command.matches('"').count(), 2, "{command}");
            assert!(!command.contains("{}") && !command.contains('%'), "{command}");
            assert!(command.contains("$env:LOCALAPPDATA 'Reelwright'"), "{command}");
            // The token is read and checked before anything else happens,
            // and the destination is validated before the step's first write.
            let token = command.find("-notmatch '^[0-9a-f]{32}$'").unwrap();
            let validated = command.find("if(Unsafe){Say 'rw-refused reparse'; return}").unwrap();
            for write in ["New-Item", "WriteAll", "Delete(", "Move-Item", "Wipe ", "::Open("] {
                if let Some(at) = command.find(write) {
                    assert!(token < at && validated < at, "{write} comes before validation in {command}");
                }
            }
            // Both take the install guard as an exclusive open the operating
            // system holds: no owner file, no age, no takeover.
            assert!(command.contains("[IO.File]::Open($k,'OpenOrCreate','ReadWrite','None')"), "{command}");
            assert!(!command.contains("LastWriteTime") && !command.contains("ReadAllText"), "{command}");
            assert!(command.len() < 8000, "inside cmd.exe's command-line limit");
        }
        // Removal takes the gate, exclusively, before it deletes anything.
        let gate = WORKER_REMOVE.find("[IO.File]::Open($q,'OpenOrCreate','ReadWrite','None')").unwrap();
        assert!(gate < WORKER_REMOVE.find("Wipe $c.FullName").unwrap());
        assert!(WORKER_RPC.contains(r"%LOCALAPPDATA%\Reelwright\worker") && !WORKER_RPC.contains("{}"));
        assert!(SFTP_WORKER_DIR.split('/').all(crate::protocol::plain_name));
        assert!(crate::protocol::plain_name(&staging_folder(&"a".repeat(32))));
    }
}
