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
//! **Installing, repairing and removing the worker** share one set of rules,
//! written once in `install_steps!`:
//! - **Validate before any write.** The Reelwright folder, the worker folder
//!   and every leaf a step will touch (the two lock files, the staging folder
//!   and its file, the temporary program, the program itself, the jobs
//!   folder, the folder a removal moves the worker to) must be an ordinary
//!   folder or file where it exists. A link or junction anywhere refuses the
//!   step before it creates, writes or deletes anything.
//! - **Locks the operating system holds** (`gate.rs`). `worker.guard` is held
//!   open exclusively, for the whole operation, by the one install, repair
//!   or removal in progress; `worker.gate` is held open, shared, by every
//!   worker process. Windows releases both when their process ends, however
//!   it ends. There is no owner file, no age and no takeover, so no check of
//!   a path can ever be separated from the change it allows.
//! - **An install is one session that stays open** (`INSTALL_SESSION`): the
//!   helper-side process takes the guard, and only that process can promote
//!   a program while it holds it. The upload goes over its own SFTP
//!   connection meanwhile. Later requests arrive through a token-specific
//!   local named pipe. Each SSH dial reads just one line at startup.
//! - **Removal closes admission and proves the worker idle before it touches
//!   anything** (`WORKER_REMOVE`): guard, then gate, then one move of the
//!   whole worker folder out of service. Each of those either succeeds or
//!   changes nothing, so a refused removal leaves every file as it was.
//! - **Older versions are fenced first, then drained, by evidence.** A
//!   worker built before the gate, and an installer from before the guard,
//!   hold neither. So an install or a removal, once it holds the guard (and,
//!   for a removal, the gate), does this before it decides anything:
//!   - **It takes the reservation older installers honour**
//!     (`worker\install.lock`, a folder only one caller can create, with
//!     an owner line older promotions check), as its own (`guarded <token>`),
//!     by the same atomic folder creation they use. One that an older
//!     installer made or wrote in the last 15 minutes (those installers treat
//!     ten minutes as abandoned) is theirs: the step refuses
//!     (`rw-legacy-install`). An older one, or one a dead install of this
//!     version left, is first set aside by one rename; if anyone else
//!     touches it meanwhile, the step refuses. From then on an older
//!     installer can't begin, and one paused since before can't promote.
//!   - **It waits for older workers to drain**: no process named
//!     `rw-worker` whose program is in this account's Reelwright folder (or
//!     can't be read), waited for up to six seconds so a status check can
//!     end. Otherwise `rw-worker-running`.
//!   - **A removal then fences every worker start, of every version**: the
//!     program is renamed out of its place and a folder takes its name,
//!     holding only the removal's marker (`reelwright.fence`, naming its
//!     token), so a later step can tell a removal's fence from anything
//!     else. Every version starts the worker only by that path, and no
//!     version's installer can put a program there (moving onto a folder
//!     moves into it). It then checks for running workers again: from that
//!     moment none can start, so "none running" stays true until the folder
//!     is moved out of service. A refusal at any point undoes the fence.
//!
//!   A refusal changes nothing but files the step created itself and puts
//!   back what it set aside. While an install runs it holds the reservation
//!   fresh as its own, checks it is still its own just before promoting,
//!   and releases it at the end. A repair needs no fence: the one thing it
//!   replaces is the program, and Windows refuses to replace a program that
//!   is running, so an older worker started meanwhile makes it refuse
//!   (`rw-refused busy`) with jobs untouched. Two first-day builds can't be
//!   held off entirely: `505c220` took no lock at all, and `075f5cf`
//!   honours the reservation when it begins but checks no owner when it
//!   promotes. Even they can't start a worker through a removal's fence (see
//!   the sixth pass in `spikes/s7-bridge/RESULT.md`).
//!
//! The token and the expected SHA-256 arrive on stdin and are accepted only
//! as lowercase hexadecimal of the exact length.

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
    ($request:expr; $($body:expr),+) => {
        concat!(
            "powershell -NoProfile -NonInteractive -Command \"",
            "$ErrorActionPreference='Stop'; function Say($m){[Console]::Out.WriteLine($m); [Console]::Out.Flush()}; ",
            $request,
            // (Paths are joined with `+'\\'`: the scripts must fit in cmd.exe's
            // command line, and every name below is fixed or a checked token.)
            "$r=Join-Path $env:LOCALAPPDATA 'Reelwright'; $d=$r+'\\worker'; $k=$r+'\\worker.guard'; $q=$r+'\\worker.gate'; ",
            "$g=$d+'\\stage-'+$t; $s=$g+'\\rw-worker.exe'; $x=$d+'\\rw-worker.'+$t+'.tmp.exe'; $e=$d+'\\rw-worker.exe'; $z=$r+'\\worker.removing-'+$t; ",
            // $om is the old marker location. The live worker must leave it
            // untouched. The .NET type aliases keep the static command below
            // the cmd.exe limit on both the installation and removal paths.
            "$v=$d+'\\rw-worker.retired-'+$t+'.exe'; $fm=$e+'\\reelwright.fence'; $il=$d+'\\install.lock'; $io=$il+'\\owner'; $kp=$r+'\\kept-'+$t; $on='\\reelwright.removing'; $om=$d+$on; $fs=[IO.File]; $ds=[IO.Directory]; $lk=[IO.FileAttributes]::ReparsePoint; $rs=$rm=$ih=$ur=$null; ",
            // Only confirmed absence is empty. GetAttributes propagates permission
            // and I/O errors even where the PowerShell provider can hide them.
            // Metadata reads and directory enumeration share a final disk-error
            // refusal. Break stops the command before it can emit a success word.
            "trap{Say 'rw-refused inspection'; break}; ",
            "function It($p){try{$null=$fs::GetAttributes($p)}catch [IO.FileNotFoundException],[IO.DirectoryNotFoundException]{return}; Get-Item -Li $p -Force}; ",
            "function Kids($p){gci -Li $p -Force}; function Link($i){$i.Attributes -band $lk}; ",
            // Folders, then files: each must be ordinary where it exists. The
            // program's place may also be an ordinary folder: a removal's fence.
            "function Linked($p,$dir){$i=It $p; [bool]($i -and ((Link $i) -or ($i.PSIsContainer -ne $dir)))}; ",
            "function Plain($p){$i=It $p; [bool]($i -and $i.PSIsContainer -and !(Link $i))}; function Fence(){Plain $e}; ",
            "function Unsafe(){foreach($p in @($r,$d,$g,$z,$il,$kp,($d+'\\jobs'))){if(Linked $p $true){return $true}}; foreach($p in @($k,$q,$s,$x,$v,$io,$om)){if(Linked $p $false){return $true}}; return ((Linked $e $false) -and !(Fence))}; ",
            // A marker's text, read only once it is known to be a small,
            // ordinary file (no folder, no link, under 99 bytes); else nothing.
            "function Txt($p){$i=It $p; if($i -and !$i.PSIsContainer -and !(Link $i) -and ($i.Length -lt 99)){$fs::ReadAllText($p)}}; ",
            // Evidence that no older lifecycle is active (see the module notes).
            // A missing or unrecognized owner is never this step's.
            "function Owner($p){Txt ($p+'\\owner')}; ",
            "function Fresh($p){$i=It $p; $ago=(Get-Date).AddMinutes(-15); $i -and ($i.CreationTime -gt $ago -or $i.LastWriteTime -gt $ago) -and ((Owner $p) -cnotmatch '^(guarded|removing) [0-9a-f]{32}$')}; ",
            // Which reservation a folder is: made when, owned by whom.
            "function Stamp($p){$i=It $p; if($i){''+$i.CreationTimeUtc.Ticks+'|'+(Owner $p)}}; ",
            "function Mine(){(Owner $il) -ceq $sign}; ",
            // A step of an older version in flight: its command line names
            // the old lock or upload and not the guard every step of this
            // version names. One that can't be looked for counts as running.
            "function Older(){try{foreach($p in @(Get-CimInstance Win32_Process -Filter 'Name=''powershell.exe'' or Name=''cmd.exe'' or Name=''certutil.exe''' -EA Stop)){$c=[string]$p.CommandLine; if($p.ProcessId -ne $PID -and $c -match 'install[.]lock|rw-worker[.]new' -and $c -notlike '*worker.guard*'){return $true}}; $false}catch{$true}}; ",
            "function Idle($check){for($n=0; $n -lt 30 -and (&$check); $n++){sleep -m 200}; !(&$check)}; ",
            "function Sum($p){try{(Get-FileHash -Li $p).Hash}catch{$null}}; ",
            // A process that ends while its path is read counts as alive
            // for that look: reading it must never end the step.
            "function Alive(){foreach($p in @(Get-Process -Name 'rw-worker' -EA 0)){$w=$null; try{$w=$p.Path}catch{}; if(!$w -or $w.StartsWith($r+'\\',[StringComparison]::OrdinalIgnoreCase)){return $true}}; return $false}; ",
            "if(Unsafe){Say 'rw-refused reparse'; return}; function Mk($p){$null=New-Item -Type Directory $p}; ",
            // Delete without ever following a link: a link is removed as a
            // link, and only an ordinary folder is entered. Everything that
            // can go goes; the answer says whether anything stayed.
            "function Sweep($p){$ok=$true; $i=Get-Item -Li $p -Force; if($i.PSIsContainer -and !(Link $i)){foreach($c in @(Kids $p)){if(!(Sweep $c.FullName)){$ok=$false}}}; try{if($i.PSIsContainer){$ds::Delete($p,$false)}else{if(!(Link $i)){$i.IsReadOnly=$false}; $fs::Delete($p)}}catch{$ok=$false}; return $ok}; ",
            // A fence is a removal's when it holds its marker (`fence <token>`)
            // and nothing else; an empty folder (a removal stopped before its
            // marker, or the seventh pass's) has nothing to lose (`Marked`).
            // Only those are cleared, by deleting the marker and then the
            // folder without recursion, so anything that appears meanwhile
            // makes it refuse. Anything else there is someone's files: a
            // removal keeps them (`$kp`), never deletes them.
            // (The marker's type and size are checked before it is read.)
            "function Marked(){try{$n=@(Kids $e)}catch{return $false}; ($n.Count -eq 0) -or (($n.Count -eq 1) -and ($n[0].Name -eq 'reelwright.fence') -and ((Txt $fm) -cmatch '^fence [0-9a-f]{32}$'))}; ",
            // Empty ordinary folders get one nonrecursive removal. Only the
            // matching removal mark authorizes Rid. A new removal brings that
            // mark inside its own install.lock; promote it without replacement
            // after the directory move, so a refused move touches no marker in
            // the live worker. The old top-level mark remains readable on retry.
            // 1 = gone, 0 = leave alone, -1 = incomplete marked cleanup,
            // -2 = nonrecursive removal refused (leave unowned contents alone).
            "function Clean($c){$p=$c.FullName; if(($c.Name -cnotmatch '^worker[.]removing-([0-9a-f]{32})$') -or !(Plain $p)){return 0}; $m='removing '+$Matches[1]; $f=$p+$on; $l=$p+'\\install.lock'; if(!(It $f) -and (Plain $l) -and ((Txt ($l+'\\owner')) -ceq $m)){$fs::Move(($l+'\\owner'),$f)}; if((Txt $f) -ceq $m){if(Rid $p){return 1}; return -1}; if(@(Kids $p)){return 0}; try{$ds::Delete($p,$false); 1}catch{-2}}; ",
            // A worker folder moved out of service is classified before it is
            // swept, now or by any later step: a fence in the program's place
            // loses its marker (only a small ordinary file that reads `fence
            // <token>`) and is deleted without recursion, so whatever else is
            // there (even something that appeared after the removal's last
            // check, or a marker that isn't one) makes that fail and is
            // someone's: the folder is moved whole, with everything in it, to
            // the first free `kept-<token>-<n>` in the Reelwright folder (never
            // `kept-<token>`, which a removal's own set-aside uses) and never
            // swept. False when it can't be moved: nothing of that moved folder
            // is swept.
            "function Spare($m){$p=$m+'\\rw-worker.exe'; if(!(Plain $p)){return $true}; $f=$p+'\\reelwright.fence'; if((Txt $f) -cmatch '^fence [0-9a-f]{32}$'){try{$fs::Delete($f)}catch{}}; try{$ds::Delete($p,$false); return $true}catch{}; $n=0; do{$y=$kp+'-'+$n; $n++}while((It $y) -and ($n -lt 50)); try{$ds::Move($p,$y); $true}catch{$false}}; ",
            // Clear a positively marked quarantine: classified (`Spare`), then everything in it
            // but its mark, then the mark and the folder, so a folder that
            // can't be cleared whole keeps its mark for the next try.
            "function Rid($m){if(!(Spare $m)){return $false}; $ok=$true; foreach($c in @(Kids $m)){if(($c.Name -ne 'reelwright.removing') -and !(Sweep $c.FullName)){$ok=$false}}; $ok -and (Sweep $m)}; ",
            // The reservation older installers honour, taken before anything
            // is decided: an older installer's fresh lock refuses; an older or
            // dead one is set aside by one rename, and what was set aside must
            // be the very lock judged stale, still stale (an older installer
            // may have taken over meanwhile): otherwise it goes back and the
            // step refuses. Then the same atomic folder creation they use,
            // signed as this step's, and the owner line held open (read
            // shared, never write or delete) for the step's whole life:
            // no older installer can wipe or rewrite it, however long the
            // step waits. Free undoes it; what it can't put back is reported.
            "function Reserve(){if(It $il){if(Fresh $il){return $false}; $j=Stamp $il; $script:rm=Join-Path $d ('install.lock.stale-'+$t); try{$ds::Move($il,$rm)}catch{$script:rm=$null; return $false}; if(((Stamp $rm) -ne $j) -or (Fresh $rm)){try{$ds::Move($rm,$il)}catch{$script:ur=$true}; $script:rm=$null; return $false}}; try{Mk $il}catch{return $false}; try{$script:ih=$fs::Open($io,'CreateNew','ReadWrite','Read'); $bytes=[Text.Encoding]::ASCII.GetBytes($sign); $ih.Write($bytes,0,$bytes.Length); $ih.Close(); $script:ih=$fs::Open($io,'Open','Read','Read'); if(!(Mine)){Let; return $false}}catch{Let; try{$ds::Delete($il,$false)}catch{$script:ur=$true}; return $false}; $script:rs=$true; return $true}; ",
            "function Let(){if($ih){$ih.Close(); $script:ih=$null}}; ",
            "function Free(){Let; if($rs -and (Mine)){Sweep $il | Out-Null}; $script:rs=$false; if($rm -and (It $rm)){if(It $il){Sweep $rm | Out-Null}else{try{$ds::Move($rm,$il)}catch{$script:ur=$true}}}; $script:rm=$null}; ",
            $($body),+,
            "\""
        )
    };
}

/// One install or repair, as one session that stays open. Its only stdin
/// line contains the public stage token and a separate private proof.
/// The proof stays in memory and authenticates each relay message even
/// if another process discovers the pipe's name.
/// After upload, INSTALL_CONTROL delivers the expected
/// SHA-256. Once the bridge has checked the worker version it delivers
/// `confirmed`, then `end`. An abandoned session expires on the helper.
///
/// **The install's last check, and the rollback copy.** A removal refused
/// part way may keep the original program as `rw-worker.retired-<token>.exe`
/// (`rw-unrestored`). Nothing at the start of a repair touches it. Only
/// `confirmed` can delete it, and `confirmed` is also the install's last
/// check: the program in place must still be the bytes this session
/// promoted, or the answer is `rw-worker-changed` and nothing is deleted.
/// Otherwise every ordinary file named exactly `rw-worker.retired-<32 hex>.exe`
/// is deleted, one at a time (no folder, link or other name is touched), and
/// the answer is `rw-retired-cleared`, or `rw-retired-left` when one stayed
/// (it is kept for the next confirmed install). A repair that is stopped,
/// cut off, refused or fails its hash check leaves it as it was.
///
/// **A fence is cleared only if it is a removal's.** A removal's fence is
/// an ordinary folder in the program's place holding one marker file,
/// `reelwright.fence` (`fence <token>`). Promotion clears it only when it
/// holds that marker and nothing else, or nothing at all, by deleting the
/// marker and then the folder without recursion; anything else in the
/// program's place refuses the promotion (`rw-refused fenced`) with nothing
/// deleted.
///
/// The helper-side process validates the destination, opens `worker.guard`
/// exclusively and keeps it open until it ends. Holding it proves no other
/// install, repair or removal of this version is alive. It then takes the
/// older installers' reservation as its own (`rw-legacy-install` if one of
/// them holds it), waits for older workers to drain (`rw-worker-running`),
/// clears what dead installs and removals of this app left, by exact name
/// only (`stage-<token>`, `rw-worker.<token>.tmp.exe` and
/// `install.lock.stale-<token>` in the worker folder, and a
/// `worker.removing-<token>` folder carrying that removal's mark). It can
/// also drop an empty unmarked quarantine with one nonrecursive delete.
/// It then creates this installation's own staging folder and prints
/// `rw-lock-acquired` (or `rw-lock-held`, or `rw-refused <reason>`). A
/// refusal removes the guard file and the worker folder if it created them,
/// and puts back the reservation it set aside. For the hash line it
/// validates again, checks the reservation is still its own, reads the
/// staged file once, hashes those bytes and writes those same bytes into
/// place (clearing a removal's fence first), printing `rw-promoted <sha256>`
/// or `rw-refused <reason>`. (Retired rollback copies are not among the
/// leftovers it clears at the start: see above.) When it ends its staging is removed, the
/// reservation released and the guard closed (`rw-lock-released`). If the
/// process is killed instead, Windows closes the guard and the next install
/// clears up.
pub const INSTALL_SESSION: &str = install_steps!(
    "if([Console]::In.ReadLine() -cnotmatch '^([0-9a-f]{32}) ([0-9a-f]{32})$'){Say 'rw-refused request'; return}; $t=$Matches[1]; $key=$Matches[2]; ";
    "$sign='guarded '+$t; ",
    "function Vacate(){if(!(Marked)){return $false}; if(It $fm){try{$fs::Delete($fm)}catch{return $false}}; try{$ds::Delete($e,$false); $true}catch{$false}}; ",
    "if(!(It $r)){Mk $r}; ",
    "$kc=!(It $k); ",
    "try{$kh=$fs::Open($k,'OpenOrCreate','ReadWrite','None')}catch{Say 'rw-lock-held'; return}; ",
    "$dc=!(It $d); ",
    "function Drop(){Free; if($dc){try{$ds::Delete($d,$false)}catch{}}; $kh.Close(); if($kc){try{$fs::Delete($k)}catch{}}; if($script:ur){Say 'rw-unrestored'}}; ",
    "if($dc){Mk $d}; ",
    "if(!(Reserve)){Drop; Say 'rw-legacy-install'; return}; ",
    "if(!(Idle {Older})){Drop; Say 'rw-legacy-install'; return}; ",
    "if(!(Idle {Alive})){Drop; Say 'rw-worker-running'; return}; ",
    "try{",
    "if(Unsafe){Say 'rw-refused reparse'; return}; ",
    // Only what this app's own steps name, exactly: a dead install's staging
    // folder and temporary program, a set-aside reservation, and folders a
    // removal moved out of service (`Clean`). Nothing else is touched.
    "foreach($c in @(Kids $d | ?{ $_.Name -cmatch '^(stage-[0-9a-f]{32}|rw-worker[.][0-9a-f]{32}[.]tmp[.]exe|install[.]lock[.]stale-[0-9a-f]{32})$' })){Sweep $c.FullName | Out-Null}; ",
    "foreach($c in @(Kids $r)){if((Clean $c) -lt 0){Say 'rw-refused cleanup'; return}}; ",
    "Mk $g; ",
    // The helper creates its pipe before announcing the guard. Message mode
    // preserves each relay's single write. The first wait covers the 600s
    // SFTP limit plus a new dial. Later waits cover status and confirmation.
    // A connected relay that never writes also expires. Neither wait needs
    // stdin EOF, which Windows PowerShell 5.1 can miss under Win32-OpenSSH.
    "$pipe=[IO.Pipes.NamedPipeServerStream]::new(('rw-'+$t),'In',1,'Message','Asynchronous'); $buf=[byte[]]::new(98); $clock=[Diagnostics.Stopwatch]::StartNew(); $wait=630000; ",
    "$ph=$null; Say 'rw-lock-acquired'; ",
    "while(($ms=$wait-$clock.ElapsedMilliseconds) -gt 0 -and $pipe.WaitForConnectionAsync().Wait([int]$ms)){$read=$pipe.ReadAsync($buf,0,98); if(!$read.Wait(5000)){break}; $c,$proof=[Text.Encoding]::ASCII.GetString($buf,0,$read.Result).Split(' '); $ok=$pipe.IsMessageComplete; $pipe.Disconnect(); if(!$ok -or $key -cne $proof){continue}; ",
    "if($c -eq 'end'){break}; ",
    // The install's last check, and the only place a rollback copy a
    // refused removal kept goes: the bytes in place must still be this
    // session's promotion (`rw-worker-changed` otherwise, nothing deleted),
    // and the bridge says `confirmed` only after the new worker answered as
    // the current version. Only ordinary files named exactly as a removal
    // names its rollback copy are deleted, one by one, never recursively;
    // one that stays is reported (`rw-retired-left`) and kept for the next
    // confirmed install.
    "if($c -eq 'confirmed'){if(!$ph -or ((Sum $e) -ne $ph)){Say 'rw-worker-changed'; continue}; $left=$false; try{$os=@(Kids $d | ?{ ($_.Name -cmatch '^rw-worker[.]retired-[0-9a-f]{32}[.]exe$') -and !$_.PSIsContainer -and !(Link $_) })}catch{$os=@(); $left=$true}; foreach($o in $os){try{$o.IsReadOnly=$false; $o.Delete()}catch{}; if(It $o.FullName){$left=$true}}; if($left){Say 'rw-retired-left'}else{Say 'rw-retired-cleared'}; continue}; ",
    "if($ph -or $c -cnotmatch '^[0-9a-f]{64}$'){Say 'rw-refused request'; continue}; ",
    "if(Unsafe){Say 'rw-refused reparse'; continue}; ",
    "if(!(Mine)){Say 'rw-refused legacy'; continue}; ",
    "try{$b=$fs::ReadAllBytes($s)}catch{Say 'rw-refused missing'; continue}; ",
    "$h=(Get-FileHash -InputStream ([IO.MemoryStream]::new($b))).Hash.ToLowerInvariant(); ",
    "if($h -ne $c){Say 'rw-refused mismatch'; continue}; ",
    "try{$fs::WriteAllBytes($x,$b); if((Fence) -and !(Vacate)){throw 'fenced'}; Move-Item -Li $x -Destination $e -Force; $ph=$h; $wait=$clock.ElapsedMilliseconds+90000; Say ('rw-promoted ' + $h)}catch{Remove-Item -Li $x -Force -EA SilentlyContinue; if($_.Exception.Message -eq 'fenced'){Say 'rw-refused fenced'}else{Say 'rw-refused busy'}}",
    "}",
    "}finally{if($pipe){$pipe.Dispose()}; if(It $g){Sweep $g | Out-Null}; Free; $kh.Close()}; ",
    "Say 'rw-lock-released'"
);

/// Relay exactly one message to the process holding this installation's
/// guard. Input is one complete line, available when this SSH call starts.
/// This process never opens the guard, changes a file, or runs the worker.
pub const INSTALL_CONTROL: &str = concat!(
    "powershell -NoProfile -NonInteractive -Command \"",
    "$ErrorActionPreference='Stop'; $line=[Console]::In.ReadLine(); ",
    "if($line -cnotmatch '^([0-9a-f]{32}) ([0-9a-f]{32}) (end|confirmed|[0-9a-f]{64})$'){exit 1}; ",
    "$p=[IO.Pipes.NamedPipeClientStream]::new('.',('rw-'+$Matches[1]),'Out','Asynchronous'); ",
    "try{$p.Connect(3000); $b=[Text.Encoding]::ASCII.GetBytes(($Matches[3]+' '+$Matches[2])); ",
    "if(!$p.WriteAsync($b,0,$b.Length).Wait(3000)){exit 1}; [Console]::WriteLine('rw-delivered')}finally{$p.Dispose()}\""
);
/// Remove the worker. Stdin: a token (it names the folder the worker is
/// moved to). In order, each step either succeeds or changes nothing:
/// 1. **The guard**, exclusively: no install, repair or removal is alive.
///    Otherwise `rw-lock-held`.
/// 2. **The gate**, exclusively, retried for up to six seconds so a status
///    check that happens to be running can end: no worker process of this
///    version exists, so no job is running, and from now on none can start.
///    Otherwise `rw-worker-running`.
/// 3. **The older installers' reservation**, taken as this removal's
///    (`rw-legacy-install` if one of them holds it).
/// 4. **Older workers drained** (`rw-worker-running`), then **every worker
///    start fenced** (the program renamed out of its place, an empty folder
///    in its name), then **drained again**: from the fence on, no worker of
///    any version can start, so this second answer holds until step 5. A
///    folder already in the program's place that is not a removal's fence
///    (it holds anything but a fence marker) is someone's files: it is first
///    moved whole to `kept-<token>` in the Reelwright folder, where it stays,
///    and a fence takes its place. A refusal moves it back.
/// 5. **One move of the whole worker folder out of service**, to
///    `worker.removing-<token>`, right after the worker folder is marked as
///    this removal's (the exclusively created reservation owner holds
///    `removing <token>`). Windows
///    refuses to move a folder while anything inside it is open (a leftover
///    program with a job file open), and then nothing has moved (the mark
///    is released with its own reservation): `rw-worker-in-use`.
///
/// Every refusal undoes the fence (its marker only if it is still this
/// removal's, the folder never recursively), puts back the reservation it
/// set aside, closes what it opened and deletes only files and folders it
/// created itself, so a refused removal leaves every file as it was. Only
/// after the move is anything deleted, and only in folders this app moved
/// out of service, now or by an earlier removal: named exactly
/// `worker.removing-<32 hex>`, an ordinary folder, holding the mark for that
/// same token. An empty unmarked folder gets one nonrecursive delete.
/// Each marked folder is first classified (`Spare`: a fence
/// that holds anything beside its marker, even something that appeared after
/// the last check, or a marker that isn't a small ordinary file reading
/// `fence <token>`, is moved whole to a free `kept-<token>[-n]` and never
/// swept), then swept, its mark last (`Rid`); then the lock files go, then
/// the Reelwright folder if nothing else is in it. Any other entry whose name
/// starts `worker.removing` (someone's backup, a link, a folder without the
/// mark) is left exactly as it is and named on a `rw-left-alone <name>`
/// line. A link met while deleting is removed as a link; what it points to
/// is not touched. Prints one `rw-files-kept <folder>` line for every kept
/// folder in the Reelwright folder (also before `rw-unrestored`), then
/// `rw-worker-removed`, or `rw-worker-removed-leftover` when a file that is
/// in use had to stay (the worker is out of service either way; the folder
/// keeps its mark, and the next install or removal clears it), or one of the
/// refusals above, or `rw-refused <reason>`.
pub const WORKER_REMOVE: &str = install_steps!(
    "$t=[Console]::In.ReadLine(); if($t -cnotmatch '^[0-9a-f]{32}$'){Say 'rw-refused request'; return}; ";
    "$sign='removing '+$t; ",
    "if(!(It $r)){Say 'rw-worker-removed'; return}; ",
    "$kc=!(It $k); $qc=!(It $q); ",
    "try{$kh=$fs::Open($k,'OpenOrCreate','ReadWrite','None')}catch{Say 'rw-lock-held'; return}; ",
    "$qh=$null; for($n=0;$n -lt 30 -and !$qh;$n++){try{$qh=$fs::Open($q,'OpenOrCreate','ReadWrite','None')}catch{sleep -m 200}}; ",
    "$fv=$fe=$kf=$false; $eh=$null; function Own(){(Txt $fm) -eq ('fence '+$t)}; function Blocked(){$w -and !((Fence) -and (!$fe -or (Own)))}; ",
    // Every folder holding files someone left in the program's place, by
    // name, each on its own line: this removal's and any an earlier one
    // kept, so a retry after a lost answer still names them.
    "function Kept(){foreach($c in @(Kids $r)){if(($c.Name -cmatch '^kept-[0-9a-f]{32}(-[0-9]{1,2})?$') -and (Plain $c.FullName)){Say ('rw-files-kept '+$c.Name)}}}; ",
    // Undo the fence, and prove the program is back: the same bytes in its
    // place. Anything else is reported, never passed off as unchanged. Files
    // someone left in the program's place that were set aside go back too.
    "function Unfence(){if($fe){if(Own){try{$fs::Delete($fm)}catch{}}; try{$ds::Delete($e,$false)}catch{}}; if($fv){if(!(It $e)){try{$fs::Move($v,$e)}catch{}}; if((Sum $e) -ne $eh){$script:ur=$true}}; if($kf){if(!(It $e)){try{$ds::Move($kp,$e)}catch{}}; if(It $kp){$script:ur=$true}}}; ",
    "function Back(){Unfence; Free; if($qh){$qh.Close()}; $kh.Close(); if($qc){try{$fs::Delete($q)}catch{}}; if($kc){try{$fs::Delete($k)}catch{}}; if($script:ur){Kept; Say 'rw-unrestored'}}; ",
    "if(!$qh){Back; Say 'rw-worker-running'; return}; ",
    "if(Unsafe){Back; Say 'rw-refused reparse'; return}; ",
    "$w=It $d; if(It $om){Back; Say 'rw-refused marker'; return}; ",
    "if($w -and !(Reserve)){Back; Say 'rw-legacy-install'; return}; ",
    "if(!(Idle {Older})){Back; Say 'rw-legacy-install'; return}; ",
    "if(!(Idle {Alive})){Back; Say 'rw-worker-running'; return}; ",
    // A folder in the program's place that isn't a removal's fence holds
    // someone's files: set aside whole, out of the worker folder, and kept
    // (`kept-<token>` in the Reelwright folder). Never swept with the worker.
    "if($w -and (Fence) -and !(Marked)){try{$ds::Move($e,$kp); $kf=$true}catch{Back; Say 'rw-worker-in-use'; return}}; ",
    "if($w -and (It $e) -is [IO.FileInfo]){$eh=Sum $e; if(!$eh){Back; Say 'rw-worker-in-use'; return}; try{$fs::Move($e,$v); $fv=$true}catch{Back; Say 'rw-worker-in-use'; return}}; ",
    "if($w -and !(It $e)){try{New-Item -ItemType Directory -Path $e | Out-Null; $fe=$true; $fs::WriteAllText($fm,('fence '+$t))}catch{}}; ",
    // The fence must be in place, positively, before the last drain and
    // before the move: an older installer may have put a program back in
    // the place meanwhile.
    "if(Blocked){Back; Say 'rw-legacy-install'; return}; ",
    "if(!(Idle {Alive})){Back; Say 'rw-worker-running'; return}; ",
    "if(Blocked){Back; Say 'rw-legacy-install'; return}; ",
    // The reservation's held owner line is inside the folder, and Windows
    // won't move a folder with a file open in it: let go of it just before
    // the move (it was made seconds ago, so older installers still honour it).
    // The worker folder is marked as this removal's just before it moves, so
    // the moved folder carries its removal-specific reservation owner. A refused
    // move releases that reservation through Back, leaving the old marker path alone.
    "Let; ",
    "if($w){try{$ds::Move($d,$z)}catch{Back; Say 'rw-worker-in-use'; return}}; ",
    // Only folders this app moved out of service are cleared (`Clean`, then
    // `Rid`: files someone put beside the fence's marker, even after the
    // last check, are kept, never swept). Anything else whose name starts
    // like one is left as it is, and named.
    "$left=$false; foreach($c in @(Kids $r)){$ok=Clean $c; if($ok -lt 0){$left=$true}; if($ok -in 0,-2 -and $c.Name -like 'worker.removing*'){Say ('rw-left-alone '+$c.Name)}}; ",
    "$qh.Close(); $kh.Close(); try{$fs::Delete($q)}catch{}; try{$fs::Delete($k)}catch{}; ",
    "Kept; if(-not @(Kids $r)){try{$ds::Delete($r,$false)}catch{}}; ",
    "if($left){Say 'rw-worker-removed-leftover'}else{Say 'rw-worker-removed'}"
);

pub const INSTALL_LOCK_ACQUIRED: &str = "rw-lock-acquired";
pub const INSTALL_LOCK_HELD: &str = "rw-lock-held";
pub const INSTALL_LOCK_RELEASED: &str = "rw-lock-released";
pub const WORKER_PROMOTED: &str = "rw-promoted ";
/// The answers to `confirmed`, the install's last check: this session's
/// promotion is in place and no rollback copy is left; it is in place and a
/// rollback copy couldn't be deleted yet (kept for the next confirmed
/// install); or the program in place isn't this session's promotion (or
/// can't be read), and nothing was deleted.
pub const RETIRED_CLEARED: &str = "rw-retired-cleared";
pub const RETIRED_LEFT: &str = "rw-retired-left";
pub const WORKER_CHANGED: &str = "rw-worker-changed";
/// Said by a removal, before its last word (and before `rw-unrestored`), once
/// for each folder in the Reelwright folder that holds files someone left in
/// the program's place: `rw-files-kept kept-<token>[-n]`. Every such folder
/// there is named, this removal's and any an earlier removal or install
/// kept, so a retry after a lost answer names them too.
pub const FILES_KEPT: &str = "rw-files-kept ";
/// Said by a removal for each entry in the Reelwright folder whose name starts
/// `worker.removing` that this app can't prove it moved there (not exactly
/// `worker.removing-<token>`, not an ordinary folder, or without that
/// removal's mark): left exactly as it is.
pub const LEFT_ALONE: &str = "rw-left-alone ";
/// The folder those are in on the helper, as the helper account itself names
/// it: the scripts use that account's own `%LOCALAPPDATA%`, which need not be
/// `AppData\Local` under its profile (it can be redirected), so the location
/// is said in those terms rather than guessed as a profile path.
pub const KEPT_PARENT: &str = r"%LOCALAPPDATA%\Reelwright";
/// A kept folder's own name, as a removal reports it: `kept-` and a token,
/// with `-<n>` when that name was taken. Anything else, however malformed
/// (not ASCII, too short or long), is refused without panicking.
pub fn kept_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("kept-") else { return false };
    // `get` refuses an index that isn't on a character boundary, so a
    // multi-byte character in the reply is refused, never sliced through.
    let Some(token) = rest.get(..32) else { return false };
    let n = &rest[32..];
    token.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        && (n.is_empty() || n.strip_prefix('-').is_some_and(|n| (1..=2).contains(&n.len()) && n.bytes().all(|c| c.is_ascii_digit())))
}
/// A name a removal left alone, as it may be shown: plain (letters, digits,
/// `.`, `_`, `-`, at most 128 bytes) and starting `worker.removing`. Any other
/// name is shown only as "a folder whose name starts worker.removing".
pub fn left_alone_name(name: &str) -> bool {
    name.starts_with("worker.removing") && name.len() <= 128 && name.bytes().all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}
pub const WORKER_REFUSED: &str = "rw-refused ";
pub const WORKER_REMOVED: &str = "rw-worker-removed";
pub const WORKER_REMOVED_LEFTOVER: &str = "rw-worker-removed-leftover";
pub const WORKER_RUNNING: &str = "rw-worker-running";
pub const WORKER_IN_USE: &str = "rw-worker-in-use";
/// A step was refused part way and couldn't put back everything it had moved
/// (the worker program, verified by its SHA-256, or an older installer's lock
/// it had set aside). Said before the refusal itself.
pub const UNRESTORED: &str = "rw-unrestored";
/// An older installer's lock was taken in the last 15 minutes.
pub const LEGACY_INSTALL: &str = "rw-legacy-install";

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
    fn unmarked_quarantine_is_never_authority_to_sweep() {
        for script in [INSTALL_SESSION, WORKER_REMOVE] {
            assert!(!script.contains("-or (Empty $p)"), "empty classified as owned");
            assert!(script.contains("if(@(Kids $p)){return 0}; try{$ds::Delete($p,$false); 1}catch{-2}"));
            assert_eq!(script.matches("if(Rid $p){return 1}; return -1").count(), 1);
            assert!(script.contains("if((Txt $f) -ceq $m){if(Rid $p){return 1}; return -1}"));
        }
    }

    #[test]
    fn a_refused_worker_move_preserves_existing_markers() {
        assert!(!WORKER_REMOVE.contains("WriteAllText($om"), "existing marker can be overwritten");
        assert!(!WORKER_REMOVE.contains("Delete($om)"), "rollback can delete a preexisting marker");
        let collision = WORKER_REMOVE.find("if(It $om){Back; Say 'rw-refused marker'; return}").unwrap();
        let reserve = WORKER_REMOVE.find("if($w -and !(Reserve))").unwrap();
        let moved = WORKER_REMOVE.find("$ds::Move($d,$z)").unwrap();
        let cleanup = WORKER_REMOVE.find("$ok=Clean $c").unwrap();
        assert!(collision < reserve && reserve < moved && moved < cleanup);
        assert!(WORKER_REMOVE.contains("$sign='removing '+$t") && INSTALL_SESSION.contains("$sign='guarded '+$t"));
        assert!(WORKER_REMOVE.contains("$fs::Open($io,'CreateNew','ReadWrite','Read')"));
    }

    #[test]
    fn inconclusive_disk_inspection_cannot_report_an_absent_worker() {
        assert!(!WORKER_REMOVE.contains("Get-Item -Li $p -Force -EA 0"), "inspection errors are discarded");
        assert!(WORKER_REMOVE.contains("catch [IO.FileNotFoundException],[IO.DirectoryNotFoundException]{return}; Get-Item -Li $p -Force"));
        assert!(WORKER_REMOVE.contains("trap{Say 'rw-refused inspection'; break}"));
        assert!(!WORKER_REMOVE.contains("gci -Li $r -Force -EA 0"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_powershell_parses_both_lifecycle_commands() {
        use std::{io::Write, os::windows::process::CommandExt, process::{Command, Stdio}};
        for (name, command) in [("install", INSTALL_SESSION), ("control", INSTALL_CONTROL), ("remove", WORKER_REMOVE)] {
            let script = command.strip_prefix("powershell -NoProfile -NonInteractive -Command \"")
                .and_then(|s| s.strip_suffix('"')).unwrap();
            // Pass the production text strictly as parser input. Never run its script block.
            let mut parser = Command::new("powershell.exe")
                .creation_flags(0x0800_0000)
                .args(["-NoProfile", "-NonInteractive", "-Command",
                    "$e=$null;$t=$null;$null=[Management.Automation.Language.Parser]::ParseInput([Console]::In.ReadToEnd(),[ref]$t,[ref]$e);if($e.Count){$e|ForEach-Object{[Console]::Error.WriteLine($_.Message)};exit 1}"])
                .stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap();
            parser.stdin.take().unwrap().write_all(script.as_bytes()).unwrap();
            let out = parser.wait_with_output().unwrap();
            assert!(out.status.success(), "{name}: {}", String::from_utf8_lossy(&out.stderr));
        }
    }

    #[cfg(windows)]
    fn isolated_lifecycle_dir() -> tempfile::TempDir {
        use std::{fs, os::windows::fs::MetadataExt, path::{Component, Prefix}};

        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path();
        assert!(matches!(root.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))));
        for parent in root.ancestors() {
            assert_eq!(fs::symlink_metadata(parent).unwrap().file_attributes() & 0x400, 0);
        }
        for name in ["local", "profile", "temp"] {
            fs::create_dir(root.join(name)).unwrap();
        }
        scratch
    }

    #[cfg(windows)]
    fn start_local_lifecycle(root: &std::path::Path, script: &str, token: &str) -> crate::ssh::Session {
        use std::{env, path::PathBuf, process::Command};

        let local = root.join("local");
        let profile = root.join("profile");
        let temp = root.join("temp");
        let system = PathBuf::from(env::var_os("SystemRoot").unwrap());
        let shell = system.join(r"System32\WindowsPowerShell\v1.0");
        let body = script.strip_prefix("powershell -NoProfile -NonInteractive -Command \"").unwrap()
            .strip_suffix('"').unwrap();
        let mut command = Command::new(shell.join("powershell.exe"));
        command.env_clear().current_dir(root);
        for name in ["SystemRoot", "WINDIR", "SystemDrive", "ComSpec", "PROCESSOR_ARCHITECTURE", "PATHEXT"] {
            if let Some(value) = env::var_os(name) {
                command.env(name, value);
            }
        }
        // Empty local process inventories keep this fixture independent of
        // other users' running programs. All file operations are real.
        command.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command",
            "function Get-CimInstance{}; function Get-Process{}; . ([ScriptBlock]::Create($env:RW_TEST_BODY))"])
            .env("RW_TEST_BODY", body).env("LOCALAPPDATA", &local)
            .env("APPDATA", &profile).env("USERPROFILE", &profile)
            .env("TEMP", &temp).env("TMP", &temp).env("PATH", &shell)
            .env("PSModulePath", shell.join("Modules"))
            .env("PSModuleAnalysisCachePath", temp.join("module-cache"));
        crate::ssh::Session::start(command, format!("{token}\n").as_bytes()).unwrap()
    }

    #[cfg(windows)]
    #[test]
    fn ordinary_files_can_be_promoted_confirmed_and_removed_locally() {
        use crate::ssh::Session;
        use sha2::{Digest, Sha256};
        use std::{fs, time::Duration};

        let scratch = isolated_lifecycle_dir();
        let local = scratch.path().join("local");
        let start = |script, token: &str| start_local_lifecycle(scratch.path(), script, token);
        let within = Duration::from_secs(25);
        let expect = |process: &mut Session, word: &str| {
            let got = process.expect(within, |line| Some(line.to_owned()));
            assert_eq!(got.as_deref(), Some(word));
        };
        let install = uuid::Uuid::new_v4().simple().to_string();
        let removal = uuid::Uuid::new_v4().simple().to_string();
        let proof = crate::worker::install_token();
        let mut session = start(INSTALL_SESSION, &format!("{install} {proof}"));
        expect(&mut session, "rw-lock-acquired");
        let bytes = b"Reelwright local lifecycle fixture. This file cannot execute.\n";
        let digest = format!("{:x}", Sha256::digest(bytes));
        let worker = local.join("Reelwright").join("worker");
        fs::write(worker.join(staging_folder(&install)).join("rw-worker.exe"), bytes).unwrap();
        let deliver = |key: &str, word: &str| {
            let mut relay = start(INSTALL_CONTROL, &format!("{install} {key} {word}"));
            expect(&mut relay, "rw-delivered");
            assert_eq!(relay.close(within).code, Some(0));
        };
        deliver(&crate::worker::install_token(), &digest);
        // Knowing the stage and pipe name confers no authority to promote.
        assert!(!worker.join("rw-worker.exe").exists());
        deliver(&proof, &digest);
        expect(&mut session, &format!("rw-promoted {digest}"));
        assert_eq!(fs::read(worker.join("rw-worker.exe")).unwrap(), bytes);
        // A second digest cannot replace the one this installer promoted.
        fs::write(worker.join(staging_folder(&install)).join("rw-worker.exe"), b"different").unwrap();
        deliver(&proof, &format!("{:x}", Sha256::digest(b"different")));
        expect(&mut session, "rw-refused request");
        assert_eq!(fs::read(worker.join("rw-worker.exe")).unwrap(), bytes);
        deliver(&proof, "confirmed");
        expect(&mut session, "rw-retired-cleared");
        deliver(&proof, "end");
        expect(&mut session, "rw-lock-released");
        assert_eq!(session.close(within).code, Some(0));
        let mut session = start(WORKER_REMOVE, &removal);
        expect(&mut session, "rw-worker-removed");
        assert_eq!(session.close(within).code, Some(0));
        assert!(!local.join("Reelwright").try_exists().unwrap());
    }

    #[cfg(windows)]
    fn run_local_removal(root: &std::path::Path) -> String {
        use std::time::Duration;
        let mut session = start_local_lifecycle(root, WORKER_REMOVE, &uuid::Uuid::new_v4().simple().to_string());
        assert_eq!(session.close(Duration::from_secs(25)).code, Some(0));
        let mut lines = Vec::new();
        while let Some(line) = session.expect(Duration::from_secs(1), |line| Some(line.to_owned())) {
            lines.push(line);
        }
        lines.join("\n")
    }

    #[cfg(windows)]
    #[test]
    fn an_abandoned_install_releases_its_guard_without_ssh_eof() {
        use std::time::Duration;
        let scratch = isolated_lifecycle_dir();
        let token = crate::worker::install_token();
        // Exercise the production idle wait with a short upload deadline.
        // The old SSH process and its stdin stay open throughout the test.
        let script = INSTALL_SESSION.replace("$wait=630000", "$wait=200");
        assert_ne!(script, INSTALL_SESSION);
        let mut held = start_local_lifecycle(scratch.path(), &script, &format!("{token} {}", crate::worker::install_token()));
        let within = Duration::from_secs(20);
        assert_eq!(held.expect(within, crate::worker::begin_word), Some(crate::worker::Begin::Acquired));
        assert_eq!(held.expect(within, |line| (line == INSTALL_LOCK_RELEASED).then_some(())), Some(()));
        assert_eq!(held.close(within).code, Some(0));
        assert_eq!(crate::worker::removal(&run_local_removal(scratch.path())), crate::worker::Removal::Removed);
    }

    #[cfg(windows)]
    #[test]
    fn pass12_cleanup_reports_ordinary_preexisting_quarantine_states() {
        use std::fs;
        let scratch = isolated_lifecycle_dir();
        let app = scratch.path().join("local/Reelwright");
        fs::create_dir(&app).unwrap();
        let quarantine = |tag: char| app.join(format!("worker.removing-{}", tag.to_string().repeat(32)));

        // The two on-disk formats an ordinary removal can leave across versions.
        for (tag, marker) in [('a', "reelwright.removing"), ('b', "install.lock/owner")] {
            let folder = quarantine(tag);
            let path = folder.join(marker);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, format!("removing {}", tag.to_string().repeat(32))).unwrap();
            fs::write(folder.join("completed.log"), b"finished").unwrap();
        }
        let empty = quarantine('c');
        fs::create_dir(&empty).unwrap();
        let unowned = quarantine('d');
        fs::create_dir(&unowned).unwrap();
        fs::write(unowned.join("notes.txt"), b"keep these notes").unwrap();
        let wrong_owner = quarantine('e');
        fs::create_dir(&wrong_owner).unwrap();
        let other_mark = format!("removing {}", "f".repeat(32));
        fs::write(wrong_owner.join("reelwright.removing"), &other_mark).unwrap();

        for _ in 0..2 {
            let output = run_local_removal(scratch.path());
            let result = crate::worker::removed("Fixture", &output).unwrap();
            assert!(!result.leftover && result.kept.is_empty(), "{output}");
            let mut reported = result.left_alone;
            reported.sort();
            let expected: Vec<_> = ['d', 'e'].into_iter()
                .map(|tag| format!(r"{KEPT_PARENT}\worker.removing-{}", tag.to_string().repeat(32))).collect();
            assert_eq!(reported, expected, "{output}");
            for path in [&quarantine('a'), &quarantine('b'), &empty] {
                assert!(!path.try_exists().unwrap());
            }
            assert_eq!(fs::read(unowned.join("notes.txt")).unwrap(), b"keep these notes");
            assert_eq!(fs::read_to_string(wrong_owner.join("reelwright.removing")).unwrap(), other_mark);
        }
    }

    #[cfg(windows)]
    #[test]
    fn pass12_preexisting_live_marker_refusal_preserves_ordinary_files() {
        use std::fs;
        let scratch = isolated_lifecycle_dir();
        let app = scratch.path().join("local/Reelwright");
        let worker = app.join("worker");
        fs::create_dir_all(&worker).unwrap();
        fs::write(worker.join("reelwright.removing"), b"prior record").unwrap();
        fs::write(worker.join("rw-worker.exe"), b"inert file").unwrap();
        let output = run_local_removal(scratch.path());
        assert_eq!(crate::worker::removal(&output), crate::worker::Removal::Marker);
        assert!(crate::worker::removed("Fixture", &output).is_err());
        assert_eq!(fs::read(worker.join("reelwright.removing")).unwrap(), b"prior record");
        assert_eq!(fs::read(worker.join("rw-worker.exe")).unwrap(), b"inert file");
        assert_eq!(fs::read_dir(&worker).unwrap().count(), 2);
        assert_eq!(fs::read_dir(&app).unwrap().count(), 1);
    }

    #[test]
    fn remote_commands_take_no_input_on_the_command_line() {
        for command in [INSTALL_SESSION, WORKER_REMOVE] {
            // One quoted script, no placeholder, no cmd variable, and every
            // path under the one folder, named through one variable.
            assert_eq!(command.matches('"').count(), 2, "{command}");
            // (An empty PowerShell `catch{}` is not a placeholder.)
            assert!(!command.replace("catch{}", "").contains("{}") && !command.contains('%'), "{command}");
            assert!(command.contains("$env:LOCALAPPDATA 'Reelwright'"), "{command}");
            // The token is read and checked before anything else happens,
            // and the destination is validated before the step's own work.
            let token = command.find("-cnotmatch '^").unwrap();
            let validated = command.find("if(Unsafe){Say 'rw-refused reparse'; return}").unwrap();
            for write in ["New-Item", "WriteAll", "Delete(", "Move-Item", "Move(", "Sweep $", "::Open("] {
                if let Some(at) = command.find(write) {
                    assert!(token < at && validated < at, "{write} comes before validation in {command}");
                }
            }
            // The guard is an exclusive open the operating system holds:
            // no owner file, no age, no takeover by path.
            assert!(command.contains("$fs::Open($k,'OpenOrCreate','ReadWrite','None')"), "{command}");
            // The older installers' reservation is taken their way (one
            // atomic folder creation, signed as this step's); an older
            // installer's fresh one only ever leads to a refusal, and an
            // abandoned one is set aside by one rename, never deleted first.
            assert!(command.contains("if(Fresh $il){return $false}; $j=Stamp $il; $script:rm=Join-Path $d ('install.lock.stale-'+$t); try{$ds::Move($il,$rm)}"), "{command}");
            // What was set aside must be the lock judged stale, still stale;
            // otherwise it goes back and the step refuses.
            assert!(command.contains("if(((Stamp $rm) -ne $j) -or (Fresh $rm)){try{$ds::Move($rm,$il)}catch{$script:ur=$true}; $script:rm=$null; return $false}"), "{command}");
            // The owner line is held open, read shared only, for the step's life.
            assert!(command.contains("$script:ih=$fs::Open($io,'Open','Read','Read')"), "{command}");
            assert!(command.contains("try{Mk $il}catch{return $false}"), "{command}");
            assert_eq!(command.matches("LastWriteTime").count(), 1, "only in Fresh");
            // In order: the guard, then the reservation, then the decision
            // that older workers have drained; nothing in the worker folder
            // changes before that decision.
            let guard = command.find("$fs::Open($k,").unwrap();
            let reserved = command.find("!(Reserve)").unwrap();
            let drained = command.find("if(!(Idle {Alive}))").unwrap();
            assert!(guard < reserved && reserved < drained, "{command}");
            assert!(command[reserved..].starts_with("!(Reserve)){Drop; Say 'rw-legacy-install'; return}") || command[reserved..].starts_with("!(Reserve)){Back; Say 'rw-legacy-install'; return}"), "{command}");
            for change in ["$ds::Move($d,$z)", "Clean $c", "Sweep $c.FullName | Out-Null", "Move-Item -Li $x"] {
                if let Some(at) = command.rfind(change) {
                    assert!(drained < at, "{change} comes before the drain check in {command}");
                }
            }
            // A refusal undoes the reservation (Free), and Free releases only
            // a reservation still this step's and puts back what it set aside.
            assert!(command.contains("function Free(){Let; if($rs -and (Mine)){Sweep $il | Out-Null}"), "{command}");
            // Older steps in flight are waited for after the reservation and
            // before the decision on workers.
            let quiet = command.find("if(!(Idle {Older}))").unwrap();
            assert!(reserved < quiet && quiet < drained, "{command}");
            assert!(command.len() < 8000, "inside cmd.exe's command-line limit: {}", command.len());
        }
        // Removal holds the guard, then the gate, then the reservation; it
        // decides older workers have drained, fences every start (the program
        // renamed, a folder in its name), decides again, and only then moves
        // the folder out of service, before it deletes anything.
        let guard = WORKER_REMOVE.find("$fs::Open($k,").unwrap();
        let gate = WORKER_REMOVE.find("$fs::Open($q,'OpenOrCreate','ReadWrite','None')").unwrap();
        let reserved = WORKER_REMOVE.find("!(Reserve)").unwrap();
        let drained = WORKER_REMOVE.find("if(!(Idle {Alive}))").unwrap();
        let renamed = WORKER_REMOVE.find("try{$fs::Move($e,$v); $fv=$true}").unwrap();
        let fenced = WORKER_REMOVE.find("try{New-Item -ItemType Directory -Path $e | Out-Null; $fe=$true; ").unwrap();
        let drained_again = WORKER_REMOVE.rfind("if(!(Idle {Alive}))").unwrap();
        let moved = WORKER_REMOVE.find("$ds::Move($d,$z)").unwrap();
        // The fence is proven in place before the last drain and again
        // before the move.
        // (A fence this removal made must still carry its own marker.)
        let fence_checked = WORKER_REMOVE.find("if(Blocked){Back; Say 'rw-legacy-install'; return}").unwrap();
        let fence_rechecked = WORKER_REMOVE.rfind("if(Blocked){Back; Say 'rw-legacy-install'; return}").unwrap();
        assert!(WORKER_REMOVE.contains("$fe=$true; $fs::WriteAllText($fm,('fence '+$t))"));
        assert!(fenced < fence_checked && fence_checked < drained_again && drained_again < fence_rechecked && fence_rechecked < moved);
        // (The first delete the removal makes, not the definition of Sweep.)
        let first_delete = WORKER_REMOVE.find("$ok=Clean $c; if($ok -lt 0){$left=$true}").unwrap();
        assert!(guard < gate && gate < reserved && reserved < drained && drained < renamed && renamed < fenced && fenced < drained_again && drained_again < moved && moved < first_delete);
        // Before the move, the only deletes are of the lock files a refusal
        // created itself and of the fence it made: its marker, then the
        // folder (never recursive).
        let body = WORKER_REMOVE.find("if(!(It $r)){Say 'rw-worker-removed'").unwrap();
        for (at, _) in WORKER_REMOVE[body..moved].match_indices("Delete(") {
            let call = &WORKER_REMOVE[body + at..body + at + 10];
            assert!(call == "Delete($q)" || call == "Delete($k)" || call == "Delete($e," || call == "Delete($fm", "{call}");
        }
        // (Its marker goes only if it is still this removal's.)
        assert!(WORKER_REMOVE.contains("function Unfence(){if($fe){if(Own){try{$fs::Delete($fm)}catch{}}; try{$ds::Delete($e,$false)}catch{}}; if($fv){if(!(It $e)){try{$fs::Move($v,$e)}catch{}}; if((Sum $e) -ne $eh){$script:ur=$true}}; if($kf){if(!(It $e)){try{$ds::Move($kp,$e)}catch{}}; if(It $kp){$script:ur=$true}}}"));
        assert!(WORKER_REMOVE.contains("function Back(){Unfence; Free;"));
        // Someone's folder in the program's place is set aside whole, out of
        // the worker folder, after the drain and before the fence and the
        // move out of service; it is never inside what the removal sweeps.
        let set_aside = WORKER_REMOVE.find("if($w -and (Fence) -and !(Marked)){try{$ds::Move($e,$kp); $kf=$true}catch{Back; Say 'rw-worker-in-use'; return}}").unwrap();
        assert!(drained < set_aside && set_aside < renamed && set_aside < fenced);
        assert!(!WORKER_REMOVE.contains("Sweep $kp") && !WORKER_REMOVE.contains("'kept-*'") && !INSTALL_SESSION.contains("'kept-*'"));
        // Clean is the common dispatcher. A strict name, an ordinary directory
        // and a token-specific mark are required before Rid can recurse.
        for script in [INSTALL_SESSION, WORKER_REMOVE] {
            assert!(!script.contains("'worker.removing-*'") && !script.contains("-like 'stage-*'"));
            assert!(script.contains("'^worker[.]removing-([0-9a-f]{32})$') -or !(Plain $p)"));
            assert!(script.contains("if((Txt $f) -ceq $m){if(Rid $p){return 1}; return -1}"));
            assert_eq!(script.matches("Rid $p").count(), 1);
            assert!(script.contains("if(!(It $f) -and (Plain $l) -and ((Txt ($l+'\\owner')) -ceq $m)){$fs::Move(($l+'\\owner'),$f)}"));
            assert!(script.contains("function Rid($m){if(!(Spare $m)){return $false}"));
            assert!(script.contains("($c.Name -ne 'reelwright.removing') -and !(Sweep $c.FullName)"));
            assert!(script.contains("function Txt($p){$i=It $p; if($i -and !$i.PSIsContainer -and !(Link $i) -and ($i.Length -lt 99)){$fs::ReadAllText($p)}}"));
            assert_eq!(script.matches("ReadAllText(").count(), 1);
            assert!(script.contains("((Txt $fm) -cmatch '^fence [0-9a-f]{32}$')") && script.contains("if((Txt $f) -cmatch '^fence [0-9a-f]{32}$'){try{$fs::Delete($f)}catch{}}"));
            assert!(script.contains("foreach($p in @($k,$q,$s,$x,$v,$io,$om)){if(Linked $p $false){return $true}}"));
        }
        assert!(INSTALL_SESSION.contains("foreach($c in @(Kids $d | ?{ $_.Name -cmatch '^(stage-[0-9a-f]{32}|rw-worker[.][0-9a-f]{32}[.]tmp[.]exe|install[.]lock[.]stale-[0-9a-f]{32})$' })){Sweep $c.FullName | Out-Null}"));
        assert!(INSTALL_SESSION.contains("if((Clean $c) -lt 0){Say 'rw-refused cleanup'; return}"));
        assert!(WORKER_REMOVE.contains("if($ok -in 0,-2 -and $c.Name -like 'worker.removing*'){Say ('rw-left-alone '+$c.Name)}"));
        assert!(WORKER_REMOVE.contains("Let; if($w){try{$ds::Move($d,$z)}catch{Back; Say 'rw-worker-in-use'; return}}"));
        // Every kept folder is named, before the last word and before an
        // unrestored refusal; a removal no longer says it only from a flag.
        assert!(WORKER_REMOVE.contains("if($script:ur){Kept; Say 'rw-unrestored'}") && WORKER_REMOVE.contains("if($left){Say 'rw-worker-removed-leftover'}"));
        assert!(!WORKER_REMOVE.contains("if($kf){Say"));
        for name in ["kept-0123456789abcdef0123456789abcdef", "kept-0123456789abcdef0123456789abcdef-1", "kept-0123456789abcdef0123456789abcdef-49"] {
            assert!(kept_name(name), "{name}");
        }
        for name in ["kept-", "kept-0123456789ABCDEF0123456789abcdef", "kept-0123456789abcdef0123456789abcde", "kept-0123456789abcdef0123456789abcdef-", "kept-0123456789abcdef0123456789abcdef-123", "kept-0123456789abcdef0123456789abcdef-x", r"..\kept-0123456789abcdef0123456789abcdef", "worker"] {
            assert!(!kept_name(name), "{name}");
        }
        // A malformed reply is refused, never sliced through a character:
        // a multi-byte character across byte 32, or anywhere in the token.
        for name in [format!("kept-{}\u{e9}", "a".repeat(31)), format!("kept-{}", "\u{e9}".repeat(16)), format!("kept-{}\u{20ac}-1", "0".repeat(30)), format!("kept-{}-\u{e9}", "0".repeat(32))] {
            assert!(!kept_name(&name), "{name}");
        }
        assert!(left_alone_name("worker.removing-backup") && left_alone_name("worker.removing") && left_alone_name(&format!("worker.removing-{}", "0".repeat(32))));
        for name in ["worker.removing backup", "worker.removing-\u{e9}", "backup", r"worker.removing-..\x"] {
            assert!(!left_alone_name(name), "{name}");
        }
        assert!(!left_alone_name(&format!("worker.removing-{}", "a".repeat(120))));
        // Only the session that holds the guard promotes, inside the guarded
        // block, after checking the reservation is still its own; a fence is
        // cleared only right before the promotion, only if it is a removal's
        // marked fence or empty, never recursively, and the promotion refuses
        // if it can't be.
        let held = INSTALL_SESSION.find("$fs::Open($k,").unwrap();
        let still_mine = INSTALL_SESSION.find("if(!(Mine)){Say 'rw-refused legacy'; continue}").unwrap();
        let unfenced = INSTALL_SESSION.find("if((Fence) -and !(Vacate)){throw 'fenced'}").unwrap();
        assert!(!INSTALL_SESSION.contains("Sweep $e") && INSTALL_SESSION.contains("try{$ds::Delete($e,$false); $true}catch{$false}"));
        // The rollback copy a refused removal kept is never swept when a
        // repair begins, only after its replacement is confirmed: the bytes
        // in place checked first, then only ordinary files of exactly the
        // rollback name, each deleted on its own (no Sweep, no recursion),
        // and any that stayed reported.
        let confirmed = INSTALL_SESSION.find("if($c -eq 'confirmed'){if(!$ph -or ((Sum $e) -ne $ph)){Say 'rw-worker-changed'; continue}; ").unwrap();
        let named = INSTALL_SESSION.find("($_.Name -cmatch '^rw-worker[.]retired-[0-9a-f]{32}[.]exe$') -and !$_.PSIsContainer -and !(Link $_)").unwrap();
        assert!(INSTALL_SESSION.contains("$lk=[IO.FileAttributes]::ReparsePoint;") && INSTALL_SESSION.matches("[IO.FileAttributes]").count() == 1);
        // (The one other mention names a removal's own copy, `$v`.)
        assert!(!INSTALL_SESSION.contains("rw-worker.retired-*") && INSTALL_SESSION.matches("rw-worker.retired-").count() == 1, "no wildcard over rollback names");
        assert_eq!(INSTALL_SESSION.matches("rw-worker[.]retired-").count(), 1);
        let end = "else{Say 'rw-retired-cleared'}; continue}; ";
        let handled = &INSTALL_SESSION[confirmed..confirmed + INSTALL_SESSION[confirmed..].find(end).unwrap() + end.len()];
        assert!(named > confirmed && !handled.contains("Sweep") && handled.contains("if(It $o.FullName){$left=$true}"), "{handled}");
        assert!(handled.contains("if($left){Say 'rw-retired-left'}else{Say 'rw-retired-cleared'}"));
        // `$ph` is this session's own promotion, set only once it is in place.
        assert_eq!(INSTALL_SESSION.matches("$ph=").count(), 2);
        assert!(INSTALL_SESSION.contains("$ph=$null; Say 'rw-lock-acquired'") && INSTALL_SESSION.contains("Move-Item -Li $x -Destination $e -Force; $ph=$h; $wait=$clock.ElapsedMilliseconds+90000; Say ('rw-promoted ' + $h)"));
        let promoted = INSTALL_SESSION.find("Move-Item -Li $x").unwrap();
        assert!(held < still_mine && still_mine < unfenced && unfenced < promoted && promoted < INSTALL_SESSION.find("}finally{").unwrap());
        assert!(INSTALL_SESSION.contains("}finally{if($pipe){$pipe.Dispose()}; if(It $g){Sweep $g | Out-Null}; Free; $kh.Close()}"));
        assert!(WORKER_RPC.contains(r"%LOCALAPPDATA%\Reelwright\worker") && !WORKER_RPC.contains("{}"));
        assert!(SFTP_WORKER_DIR.split('/').all(crate::protocol::plain_name));
        assert!(crate::protocol::plain_name(&staging_folder(&"a".repeat(32))));
        // The lock files the scripts name are the ones the worker uses.
        for script in [INSTALL_SESSION, WORKER_REMOVE] {
            assert!(script.contains(&format!("'\\{}'", crate::gate::GUARD_FILE)) && script.contains(&format!("'\\{}'", crate::gate::GATE_FILE)));
        }
    }
}
