//! The user's originals in a film's assets/ (rw_core::originals), through the `rw` binary the app
//! runs: read-only when they arrive, a second name in .reelwright/originals/ to put them back from,
//! and the dock's Remove, Put back and Let it go.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    os::windows::io::AsRawHandle,
    path::{Path, PathBuf},
    process::Command,
};
use windows_sys::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle};

fn rw(film: &Path, action: &str, args: &[&str]) -> Result<Value> {
    run(Command::new(env!("CARGO_BIN_EXE_rw")).args(["assets", action]).arg(film).args(args))
}
fn run(c: &mut Command) -> Result<Value> {
    let out = c.output()?;
    let reply: Value = serde_json::from_slice(&out.stdout).with_context(|| String::from_utf8_lossy(&out.stderr).into_owned())?;
    ensure!(out.status.success() && reply["ok"] == true, "{reply}");
    Ok(reply)
}
fn refused(film: &Path, action: &str, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_rw")).args(["assets", action]).arg(film).args(args).output().unwrap();
    assert!(!out.status.success(), "{action} {args:?} was accepted");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// (volume, index, links) of a name.
fn file_id(p: &Path) -> Option<(u32, u64, u32)> {
    let f = fs::File::open(p).ok()?;
    let mut i = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: f is live and i is writable.
    (unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut i) } != 0)
        .then(|| (i.dwVolumeSerialNumber, (u64::from(i.nFileIndexHigh) << 32) | u64::from(i.nFileIndexLow), i.nNumberOfLinks))
}
fn read_only(p: &Path) -> bool {
    fs::metadata(p).is_ok_and(|m| m.permissions().readonly())
}
/// What Git Bash's rm, Node's unlink or `del /f` do to a read-only file: clear the flag, delete.
fn force_delete(p: &Path) -> Result<()> {
    let mut perm = fs::metadata(p)?.permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perm.set_readonly(false);
    fs::set_permissions(p, perm)?;
    fs::remove_file(p)?;
    Ok(())
}

struct Film {
    _dir: tempfile::TempDir,
    root: PathBuf,
    film: PathBuf,
}
impl Film {
    fn new() -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().to_path_buf();
        let film = root.join("film");
        fs::create_dir(&film)?;
        Ok(Self { _dir: dir, root, film })
    }
    /// Add a file through the app's import (`rw assets add`), as a drop on the Assets dock does.
    fn add(&self, name: &str, bytes: &[u8]) -> Result<Value> {
        let from = self.root.join("from");
        fs::create_dir_all(&from)?;
        let source = from.join(name);
        fs::write(&source, bytes)?;
        rw(&self.film, "add", &[source.to_str().unwrap()])
    }
    fn asset(&self, name: &str) -> PathBuf {
        self.film.join("assets").join(name)
    }
    fn kept(&self, name: &str) -> PathBuf {
        self.film.join(".reelwright/originals").join(name)
    }
    fn originals(&self) -> Result<Value> {
        Ok(rw(&self.film, "index", &[])?["originals"].clone())
    }
}

#[test]
fn an_original_arrives_read_only_with_a_second_name_and_ordinary_writes_and_deletes_are_refused() -> Result<()> {
    let f = Film::new()?;
    let added = f.add("take.wav", b"the user's take")?;
    let (asset, kept) = (f.asset("take.wav"), f.kept("take.wav"));
    assert!(read_only(&asset), "the original is read-only");
    let (a, k) = (file_id(&asset).unwrap(), file_id(&kept).unwrap());
    assert_eq!((a.0, a.1), (k.0, k.1), "the second name is the same file");
    assert_eq!(a.2, 2, "two names, no copy");
    assert_eq!(added["originals"], json!([]));
    // A scan still reads it: the disk layer accepts this one pair of links.
    let index = rw(&f.film, "index", &[])?;
    assert_eq!(index["index"]["assets"][0]["file"], "assets/take.wav");

    // What a chat's tools do that respect the flag.
    assert!(fs::write(&asset, b"overwritten").is_err(), "a write over it");
    let _ = Command::new("cmd.exe").args(["/d", "/c", "del"]).arg(&asset).output()?;
    let _ = Command::new("powershell.exe").args(["-NoProfile", "-Command", "Remove-Item -LiteralPath $args[0]"]).arg(&asset).output()?;
    let _ = Command::new("powershell.exe").args(["-NoProfile", "-Command", "Set-Content -LiteralPath $args[0] -Value x"]).arg(&asset).output()?;
    assert_eq!(fs::read(&asset)?, b"the user's take", "del, Remove-Item and Set-Content left it");
    assert_eq!(f.originals()?, json!([]));
    Ok(())
}

#[test]
fn a_deleted_original_is_put_back_and_one_let_go_frees_its_second_name() -> Result<()> {
    let f = Film::new()?;
    f.add("take.wav", b"the user's take")?;
    let id = rw(&f.film, "index", &[])?["index"]["assets"][0]["id"].clone();
    // Rust's remove_file (Codex's patch tool) deletes a read-only file: only the name goes.
    fs::remove_file(f.asset("take.wav"))?;
    let now = rw(&f.film, "index", &[])?;
    assert_eq!(now["index"]["assets"], json!([]));
    assert_eq!(now["originals"], json!([{ "file": "assets/take.wav", "state": "deleted", "size": 15 }]));

    let back = rw(&f.film, "restore", &["--file", "assets/take.wav"])?;
    assert_eq!(fs::read(f.asset("take.wav"))?, b"the user's take");
    assert!(read_only(&f.asset("take.wav")));
    assert_eq!(back["index"]["assets"][0]["id"], id);
    assert_eq!(back["originals"], json!([]));
    assert_eq!(file_id(&f.asset("take.wav")).unwrap().2, 2);

    // Deleted again, and this time let go: the second name goes, nothing is left to put back.
    force_delete(&f.asset("take.wav"))?;
    let gone = rw(&f.film, "forget", &["--file", "assets/take.wav"])?;
    assert_eq!(gone["originals"], json!([]));
    assert!(!f.kept("take.wav").exists());
    assert!(refused(&f.film, "restore", &["--file", "assets/take.wav"]).contains("keeps no original"));
    Ok(())
}

#[test]
fn a_replaced_original_comes_back_and_the_other_file_stays_beside_it() -> Result<()> {
    let f = Film::new()?;
    f.add("take.wav", b"the user's take")?;
    // `cp -f` over a read-only file: the name is taken away and a new file made in its place.
    force_delete(&f.asset("take.wav"))?;
    fs::write(f.asset("take.wav"), b"the chat's version")?;
    assert_eq!(f.originals()?, json!([{ "file": "assets/take.wav", "state": "changed", "size": 15 }]));
    let back = rw(&f.film, "restore", &["--file", "assets/take.wav"])?;
    assert_eq!(fs::read(f.asset("take.wav"))?, b"the user's take");
    assert_eq!(fs::read(f.asset("take (changed).wav"))?, b"the chat's version");
    let files: Vec<&str> = back["index"]["assets"].as_array().unwrap().iter().map(|a| a["file"].as_str().unwrap()).collect();
    assert_eq!(files, ["assets/take (changed).wav", "assets/take.wav"]);
    assert_eq!(back["originals"], json!([]));
    assert!(refused(&f.film, "forget", &["--file", "assets/take.wav"]).contains("still in the film"));
    Ok(())
}

/// Explorer's Delete renames the file into the Recycle Bin, on the same volume: a third name
/// would be refused by the disk check, so Put back copies it in and pairs the copy.
#[test]
fn put_back_while_the_recycle_bin_still_holds_the_original() -> Result<()> {
    let f = Film::new()?;
    let added = f.add("take.wav", b"the user's take")?;
    let id = added["index"]["assets"][0]["id"].clone();
    let recycled = f.root.join("$R0001.wav");
    fs::rename(f.asset("take.wav"), &recycled)?;
    assert_eq!(f.originals()?, json!([{ "file": "assets/take.wav", "state": "deleted", "size": 15 }]));
    let back = rw(&f.film, "restore", &["--file", "assets/take.wav"])?;
    assert_eq!(back["index"]["assets"][0]["id"], id);
    assert_eq!(back["originals"], json!([]));
    let (a, k, r) = (file_id(&f.asset("take.wav")).unwrap(), file_id(&f.kept("take.wav")).unwrap(), file_id(&recycled).unwrap());
    assert_eq!((a.1, a.2), (k.1, 2), "the put-back file and its second name are one pair");
    assert_ne!(a.1, r.1, "not linked to the Recycle Bin's");
    assert_eq!(r.2, 1);
    assert!(read_only(&f.asset("take.wav")));
    assert_eq!(fs::read(&recycled)?, b"the user's take", "the Recycle Bin's is as it was");
    // The disk layer's permanent directory anchor (which the asset index skips) aside.
    let names: Vec<_> = fs::read_dir(f.film.join("assets"))?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !n.eq_ignore_ascii_case("!directory-anchor"))
        .collect();
    assert_eq!(names, ["take.wav"], "nothing left over in assets/");
    Ok(())
}

#[test]
fn the_same_bytes_added_again_leave_nothing_to_put_back() -> Result<()> {
    let f = Film::new()?;
    f.add("take.wav", b"the user's take")?;
    fs::remove_file(f.asset("take.wav"))?;
    let again = f.add("take.wav", b"the user's take")?;
    assert_eq!(again["originals"], json!([]));
    assert_eq!(file_id(&f.asset("take.wav")).unwrap().2, 2);
    Ok(())
}

#[test]
fn the_apps_remove_takes_the_original_and_its_second_name() -> Result<()> {
    let f = Film::new()?;
    let added = f.add("take.wav", b"the user's take")?;
    let id = added["index"]["assets"][0]["id"].as_str().unwrap().to_owned();
    let removed = rw(&f.film, "remove", &["--file", "assets/take.wav", "--expected-id", &id])?;
    assert_eq!(removed["index"]["assets"], json!([]));
    assert_eq!(removed["originals"], json!([]), "nothing to put back: the user removed it");
    assert!(!f.asset("take.wav").exists() && !f.kept("take.wav").exists());
    Ok(())
}

#[test]
fn a_new_file_under_an_old_originals_name_keeps_the_old_one_too() -> Result<()> {
    let f = Film::new()?;
    f.add("take.wav", b"first take")?;
    force_delete(&f.asset("take.wav"))?;
    let second = f.add("take.wav", b"second take")?;
    assert_eq!(fs::read(f.asset("take.wav"))?, b"second take");
    assert_eq!(second["originals"], json!([{ "file": "assets/take (earlier).wav", "state": "deleted", "size": 10 }]));
    rw(&f.film, "restore", &["--file", "assets/take (earlier).wav"])?;
    assert_eq!(fs::read(f.asset("take (earlier).wav"))?, b"first take");
    assert_eq!(fs::read(f.asset("take.wav"))?, b"second take");
    Ok(())
}

#[test]
fn only_the_films_own_pair_of_names_is_accepted() -> Result<()> {
    let f = Film::new()?;
    rw(&f.film, "index", &[])?;
    // A file outside the film linked into assets/: refused, as before.
    let outside = f.root.join("outside.txt");
    fs::write(&outside, b"not the film's")?;
    fs::hard_link(&outside, f.asset("x.txt"))?;
    assert!(refused(&f.film, "index", &[]).contains("hard-linked"));
    // The same file also given the store's name: three names, one outside, still refused.
    fs::create_dir_all(f.kept(""))?;
    fs::hard_link(&outside, f.kept("x.txt"))?;
    assert!(refused(&f.film, "index", &[]).contains("hard-linked"));
    fs::remove_file(f.asset("x.txt"))?;
    fs::remove_file(f.kept("x.txt"))?;
    // Two names in the film, but not the pair: refused.
    fs::write(f.asset("y.txt"), b"y")?;
    fs::hard_link(f.asset("y.txt"), f.asset("y2.txt"))?;
    assert!(refused(&f.film, "index", &[]).contains("hard-linked"));
    Ok(())
}

#[test]
fn a_film_in_onedrive_gets_the_flag_but_no_second_name() -> Result<()> {
    let f = Film::new()?;
    let from = f.root.join("from");
    fs::create_dir_all(&from)?;
    fs::write(from.join("take.wav"), b"the user's take")?;
    run(Command::new(env!("CARGO_BIN_EXE_rw")).args(["assets", "add"]).arg(&f.film).arg(from.join("take.wav")).env("OneDrive", &f.root))?;
    assert!(read_only(&f.asset("take.wav")));
    assert!(!f.kept("take.wav").exists());
    assert_eq!(file_id(&f.asset("take.wav")).unwrap().2, 1);
    Ok(())
}

/// The real tools a film chat reaches for, on a real clip: ffmpeg 9 re-encoding in place is
/// refused; Git Bash's rm and Node's unlink delete it anyway, and it comes back whole.
/// Needs RW_FFMPEG; Git Bash and Node are used when they're installed.
#[test]
#[ignore = "needs ffmpeg: set RW_FFMPEG"]
fn real_tools_against_a_real_clip() -> Result<()> {
    let ffmpeg = PathBuf::from(std::env::var_os("RW_FFMPEG").context("set RW_FFMPEG")?);
    let f = Film::new()?;
    let from = f.root.join("from");
    fs::create_dir_all(&from)?;
    let clip = from.join("interview.mp4");
    let made = Command::new(&ffmpeg)
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=s=320x180:r=30:d=2", "-f", "lavfi", "-i", "sine=f=440:d=2", "-c:v", "libx264", "-c:a", "aac", "-shortest"])
        .arg(&clip)
        .status()?;
    ensure!(made.success(), "ffmpeg made no clip");
    let added = run(Command::new(env!("CARGO_BIN_EXE_rw")).args(["assets", "add"]).arg(&f.film).arg(&clip).arg(format!("--ffmpeg={}", ffmpeg.display())))?;
    let id = added["index"]["assets"][0]["id"].as_str().unwrap().to_owned();
    let asset = f.asset("interview.mp4");
    let hash = || rw_core::project::file_hash(&asset).unwrap_or_default();

    // An in-place "clean up": ffmpeg -y over the original.
    let over = Command::new(&ffmpeg).args(["-v", "error", "-y", "-i"]).arg(&clip).args(["-af", "highpass=f=200", "-c:v", "copy"]).arg(&asset).output()?;
    println!("ffmpeg -y over the original: exit {:?}, {}", over.status.code(), String::from_utf8_lossy(&over.stderr).trim());
    assert!(!over.status.success());
    assert_eq!(hash(), id, "the original's bytes are as they were");

    let mut tools: Vec<(&str, Command)> = Vec::new();
    for bash in [r"C:\Program Files\Git\usr\bin\rm.exe", r"C:\Program Files\Git\bin\bash.exe"] {
        if Path::new(bash).exists() && bash.ends_with("rm.exe") {
            let mut c = Command::new(bash);
            c.arg("-f").arg(&asset);
            tools.push(("Git Bash rm -f", c));
        }
    }
    if Command::new("node").arg("--version").output().is_ok_and(|o| o.status.success()) {
        let mut c = Command::new("node");
        c.args(["-e", "require('fs').unlinkSync(process.argv[1])"]).arg(&asset);
        tools.push(("Node unlinkSync", c));
    }
    let mut c = Command::new("cmd.exe");
    c.args(["/d", "/c", "del", "/f"]).arg(&asset);
    tools.push(("del /f", c));
    for (what, mut c) in tools {
        let out = c.output()?;
        let state = f.originals()?;
        println!("{what}: exit {:?}; the file is {}; the dock says {state}", out.status.code(), if asset.exists() { "there" } else { "gone" });
        assert!(!asset.exists(), "{what} deleted it");
        assert_eq!(state, json!([{ "file": "assets/interview.mp4", "state": "deleted", "size": fs::metadata(f.kept("interview.mp4"))?.len() }]));
        rw(&f.film, "restore", &["--file", "assets/interview.mp4"])?;
        assert_eq!(hash(), id, "put back whole after {what}");
        assert!(read_only(&asset));
    }
    Ok(())
}

/// A put-back by copy (the Recycle Bin still holds the original) of a large file, stopped part way, as the Studio
/// stops an engine that goes quiet: nothing is left in assets/ (the copy is staged in the film's folder and named
/// there only once checked), the original and its second name are as they were, the next read of the folder clears
/// the staged copy, and Put back then works.
#[test]
#[ignore = "writes about 3 GB"]
fn a_put_back_stopped_part_way_leaves_nothing_in_assets_and_the_next_read_clears_its_staged_copy() -> Result<()> {
    let f = Film::new()?;
    let from = f.root.join("from");
    fs::create_dir_all(&from)?;
    let bytes = 900u64 << 20;
    // A file of zeros, made without writing them.
    fs::File::create(from.join("long-take.mov"))?.set_len(bytes)?;
    rw(&f.film, "add", &[from.join("long-take.mov").to_str().unwrap()])?;
    let recycled = f.root.join("$R0001.mov");
    fs::rename(f.asset("long-take.mov"), &recycled)?;
    let in_assets = || -> Vec<String> {
        fs::read_dir(f.film.join("assets"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| !n.eq_ignore_ascii_case("!directory-anchor"))
            .collect()
    };
    let staged = || -> Vec<PathBuf> {
        fs::read_dir(&f.film)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(".rw-asset-copy-"))
            .map(|e| e.path())
            .collect()
    };
    let mut child = Command::new(env!("CARGO_BIN_EXE_rw"))
        .args(["assets", "restore"])
        .arg(&f.film)
        .args(["--file", "assets/long-take.mov"])
        .stdout(std::process::Stdio::null())
        .spawn()?;
    // Stopped once its copy has begun, wherever that copy is made.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        ensure!(child.try_wait()?.is_none(), "the put-back ended before it could be stopped part way");
        ensure!(std::time::Instant::now() < until, "no copy began");
        let began = staged().iter().chain(in_assets().iter().map(|n| f.asset(n)).collect::<Vec<_>>().iter()).any(|p| fs::metadata(p).is_ok_and(|m| m.len() > 0));
        if began {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    child.kill()?;
    child.wait()?;
    assert_eq!(in_assets(), Vec::<String>::new(), "a stopped put-back left this in assets/");
    let left = staged();
    assert_eq!(left.len(), 1, "{left:?}");
    let partial = fs::metadata(&left[0])?.len();
    assert_eq!(file_id(&f.kept("long-take.mov")).map(|k| k.2), Some(2), "the original's two names are as they were");
    assert_eq!(f.originals()?, json!([{ "file": "assets/long-take.mov", "state": "deleted", "size": bytes }]));
    assert_eq!(staged(), Vec::<PathBuf>::new(), "the next read left the stopped put-back's staged copy");
    let back = rw(&f.film, "restore", &["--file", "assets/long-take.mov"])?;
    assert_eq!(back["originals"], json!([]));
    assert_eq!(in_assets(), ["long-take.mov"]);
    assert_eq!(staged(), Vec::<PathBuf>::new());
    println!("Stopped with {partial} of {bytes} bytes staged; nothing in assets/; the next read cleared it; put back again.");
    Ok(())
}
