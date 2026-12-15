//! The setup MCP tools' app side (docs/SOCIAL-SETUP.md §5). `rw-agent-mcp mcp
//! --setup-channel DIR` exposes the tools to a setup chat only, and forwards
//! each call through DIR (`setup-request.json`, answered by
//! `setup-result.json`); [`serve`] answers them here, in the app, while the
//! chat's message runs.
//!
//! Secrets never reach the agent: `secret_capture_clipboard` reads the
//! clipboard here, checks it against the app's own format for that kind of key
//! (never one the agent supplies; every mismatch gets the same answer), stores it through
//! `rw_publish`'s Credential Manager vault and clears the clipboard;
//! `secret_prompt` takes the value from the app's own masked dialog. Each tool
//! answers with the stored item's name only. Every value stored this run is
//! also kept (in memory, wiped on drop) to redact it from turn records, events
//! and tool answers, should it appear anywhere.
use crate::socials::{self, FILES, PLATFORMS, SetupChat, kb_file, kb_root, now_ms, valid_platform};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use zeroize::Zeroizing;

/// The tools a setup chat has, by name (rw-agent-mcp's setup router serves exactly these).
pub const TOOLS: [&str; 10] = [
    "kb_index",
    "kb_read",
    "kb_search",
    "platform_status",
    "checklist_set",
    "handoff",
    "connect_start",
    "secret_capture_clipboard",
    "secret_prompt",
    "kb_report_drift",
];

/* ------------------------------------------------------------ secrets */

/// A secret on its way to Credential Manager. Deliberately implements neither
/// Debug, Display, Serialize nor Clone; wiped from memory when dropped.
pub struct Sensitive(Zeroizing<String>);
impl Sensitive {
    pub fn new(value: String) -> Self {
        Self(Zeroizing::new(value))
    }
    fn trimmed(&self) -> &str {
        self.0.trim()
    }
}

/// Every value stored this run, to redact wherever it might show.
static STORED: LazyLock<Mutex<Vec<Zeroizing<String>>>> = LazyLock::new(Mutex::default);
const REDACTED: &str = "[stored secret]";

/// Add values stored before this run (or elsewhere) to the redaction list.
pub fn remember_all(values: impl IntoIterator<Item = Zeroizing<String>>) {
    for v in values {
        remember(v.trim());
    }
}

/// At the start of a setup message: the items in the list of stored setup
/// secrets are read back from Credential Manager into (wiped-on-drop) memory,
/// so they are redacted even after a restart; the host adds the connected
/// accounts' sign-ins.
fn preload(root: &Path, store: &dyn SecretStore, host: &dyn Host) {
    remember_all(stored(root).iter().filter_map(|item| store.read(&item.target).ok().flatten()));
    host.preload_redaction();
}

fn remember(value: &str) {
    if value.len() >= 4 {
        let mut all = STORED.lock().unwrap();
        if !all.iter().any(|v| v.as_str() == value) {
            all.push(Zeroizing::new(value.to_owned()));
        }
    }
}
/// Text with every value stored this run replaced by "[stored secret]".
pub fn redact(text: &str) -> String {
    let all = STORED.lock().unwrap();
    let mut out = text.to_owned();
    for v in all.iter() {
        if out.contains(v.as_str()) {
            out = out.replace(v.as_str(), REDACTED);
        }
    }
    out
}
/// The same, for every string in a JSON value (an event, a tool answer).
pub fn redact_value(v: &mut Value) {
    match v {
        Value::String(s) => {
            let r = redact(s);
            if r != *s {
                *s = r;
            }
        }
        Value::Array(a) => a.iter_mut().for_each(redact_value),
        Value::Object(o) => o.values_mut().for_each(redact_value),
        _ => {}
    }
}

/// Where a setup secret goes in Credential Manager.
pub enum Target {
    /// An app registration's private half: `Reelwright/build/<platform>-client-secret`, UserName = the public app ID.
    Build { platform: String, public_id: String },
    /// Another key or a password the user chose to keep, in Reelwright's own namespace.
    Setup { platform: String, kind: String },
}

/// Credential Manager (the app) or a test double.
pub trait SecretStore: Sync {
    /// Store the value; answer the target's name.
    fn put(&self, target: &Target, value: &str) -> Result<String>;
    fn remove(&self, target: &str) -> Result<()>;
    /// A stored item's value, for the redaction list only.
    fn read(&self, _target: &str) -> Result<Option<Zeroizing<String>>> {
        Ok(None)
    }
    /// What is stored at `target` now, in words for a confirmation card (None: nothing).
    fn existing(&self, _target: &Target) -> Result<Option<String>> {
        Ok(None)
    }
}
/// Windows Credential Manager through `rw_publish`'s vault.
pub struct Vault;
impl SecretStore for Vault {
    fn put(&self, target: &Target, value: &str) -> Result<String> {
        match target {
            Target::Build { platform, public_id } => rw_publish::store_build_registration(platform, public_id, value),
            Target::Setup { platform, kind } => rw_publish::store_setup_secret(platform, kind, value),
        }
    }
    fn remove(&self, target: &str) -> Result<()> {
        rw_publish::remove_setup_target(target)
    }
    fn read(&self, target: &str) -> Result<Option<Zeroizing<String>>> {
        rw_publish::read_setup_target(target)
    }
    fn existing(&self, target: &Target) -> Result<Option<String>> {
        Ok(match target {
            Target::Build { platform, .. } => rw_publish::stored_build_registration(platform)?.map(|id| {
                let name = crate::socials::platform_name(platform);
                if id.is_empty() { format!("the {name} app registration stored on this PC") } else { format!("the {name} app registration stored on this PC (app ID {id})") }
            }),
            Target::Setup { platform, kind } => rw_publish::setup_secret_present(platform, kind)?
                .then(|| format!("the {} {} stored on this PC during setup", crate::socials::platform_name(platform), kind.replace('_', " "))),
        })
    }
}

/// Whether Windows clipboard history (Win+V) still holds a captured value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum History {
    /// Clipboard history is off.
    Off,
    /// It was on, and the captured value's entry was removed.
    Removed,
    /// It is on and the entry could not be removed: it may still hold a copy.
    MayHoldCopy,
}

/// The clipboard (the app) or a test double.
pub trait Clipboard {
    fn read(&mut self) -> Result<Option<Sensitive>>;
    fn clear(&mut self) -> Result<()>;
    /// Remove `value`'s entry from clipboard history, after [`Clipboard::clear`].
    fn forget(&mut self, _value: &str) -> History {
        History::Off
    }
}

/// Clears the clipboard (and the value's clipboard-history entry) once a
/// value was read and accepted, on every path: stored, or failed part way.
struct Wipe<'a> {
    clipboard: &'a mut dyn Clipboard,
    value: &'a str,
    done: Option<(bool, History)>,
}
impl Wipe<'_> {
    fn now(&mut self) -> (bool, History) {
        if self.done.is_none() {
            let cleared = self.clipboard.clear().is_ok();
            self.done = Some((cleared, self.clipboard.forget(self.value)));
        }
        self.done.unwrap_or((false, History::MayHoldCopy))
    }
}
impl Drop for Wipe<'_> {
    fn drop(&mut self) {
        self.now();
    }
}

/// Whether the user has Windows clipboard history on (HKCU\Software\Microsoft\Clipboard).
fn clipboard_history_on() -> bool {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    let key: Vec<u16> = "Software\\Microsoft\\Clipboard\0".encode_utf16().collect();
    let name: Vec<u16> = "EnableClipboardHistory\0".encode_utf16().collect();
    let (mut data, mut size) = (0u32, 4u32);
    let read = unsafe { RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), (&mut data as *mut u32).cast(), &mut size) };
    read == 0 && data != 0
}
/// The Windows clipboard's text.
pub struct WindowsClipboard;
struct Open;
impl Open {
    fn new() -> Result<Self> {
        use windows_sys::Win32::System::DataExchange::OpenClipboard;
        // Another program may hold the clipboard for a moment.
        for _ in 0..20 {
            if unsafe { OpenClipboard(std::ptr::null_mut()) } != 0 {
                return Ok(Self);
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        bail!("Another program is holding the clipboard. Try again in a moment.")
    }
}
impl Drop for Open {
    fn drop(&mut self) {
        unsafe { windows_sys::Win32::System::DataExchange::CloseClipboard() };
    }
}
impl Clipboard for WindowsClipboard {
    fn read(&mut self) -> Result<Option<Sensitive>> {
        use windows_sys::Win32::System::{
            DataExchange::{GetClipboardData, IsClipboardFormatAvailable},
            Memory::{GlobalLock, GlobalSize, GlobalUnlock},
            Ole::CF_UNICODETEXT,
        };
        let _open = Open::new()?;
        if unsafe { IsClipboardFormatAvailable(CF_UNICODETEXT as u32) } == 0 {
            return Ok(None);
        }
        let handle = unsafe { GetClipboardData(CF_UNICODETEXT as u32) };
        if handle.is_null() {
            return Ok(None);
        }
        let data = unsafe { GlobalLock(handle) } as *const u16;
        ensure!(!data.is_null(), "The clipboard could not be read.");
        let units = unsafe { GlobalSize(handle) } / 2;
        let wide = Zeroizing::new(unsafe { std::slice::from_raw_parts(data, units) }.iter().copied().take_while(|&c| c != 0).collect::<Vec<u16>>());
        unsafe { GlobalUnlock(handle) };
        Ok(String::from_utf16(&wide).ok().map(Sensitive::new))
    }
    fn clear(&mut self) -> Result<()> {
        use windows_sys::Win32::System::DataExchange::EmptyClipboard;
        let _open = Open::new()?;
        ensure!(unsafe { EmptyClipboard() } != 0, "The clipboard could not be cleared.");
        Ok(())
    }
    fn forget(&mut self, value: &str) -> History {
        use windows::ApplicationModel::DataTransfer::{Clipboard as History_, ClipboardHistoryItemsResultStatus, StandardDataFormats};
        if !clipboard_history_on() {
            return History::Off;
        }
        // The newest few entries: the site's Copy put the value there moments ago.
        let removed = (|| -> windows::core::Result<bool> {
            let found = History_::GetHistoryItemsAsync()?.join()?;
            if found.Status()? != ClipboardHistoryItemsResultStatus::Success {
                return Ok(false);
            }
            let (items, text) = (found.Items()?, StandardDataFormats::Text()?);
            let mut removed = false;
            for i in 0..items.Size()?.min(10) {
                let item = items.GetAt(i)?;
                let view = item.Content()?;
                if !view.Contains(&text)? {
                    continue;
                }
                let held = view.GetTextAsync()?.join()?;
                let held = Zeroizing::new(String::from_utf16_lossy(&held));
                if held.trim() == value {
                    removed |= History_::DeleteItemFromHistory(&item)?;
                }
            }
            Ok(removed)
        })();
        if removed.unwrap_or(false) { History::Removed } else { History::MayHoldCopy }
    }
}

/// What a captured value must look like, so a wrong copy is refused instead of
/// stored. The app owns it (per platform and kind: the knowledge base's
/// `facts.json`, else [`Format::builtin`]); the agent never supplies one, so a
/// refusal can never be steered to test the clipboard's contents.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Format {
    #[serde(default)]
    pub prefix: Option<String>,
    pub min_length: usize,
    pub max_length: usize,
    /// "hex", "alnum", "base64url", "token" (letters, digits and `-_.=+/`) or "printable".
    pub charset: String,
}
impl Format {
    fn new(prefix: Option<&str>, min_length: usize, max_length: usize, charset: &str) -> Self {
        Self { prefix: prefix.map(str::to_owned), min_length, max_length, charset: charset.to_owned() }
    }
    /// The built-in formats: the app registrations' secrets Reelwright signs in
    /// with, and 8 to 256 printable characters for anything else (a password).
    fn builtin(platform: &str, kind: &str) -> Self {
        match (platform, kind) {
            // A Meta app secret: 32 hex digits.
            ("instagram", "client_secret") => Self::new(None, 32, 32, "hex"),
            // LinkedIn: older secrets are 16 letters and digits, newer ones "WPL_AP1." and base64.
            ("linkedin", "client_secret") => Self::new(None, 16, 128, "token"),
            // A Google OAuth client secret: "GOCSPX-" and base64url.
            ("youtube", "client_secret") => Self::new(Some("GOCSPX-"), 24, 64, "base64url"),
            _ => Self::new(None, 8, 256, "printable"),
        }
    }
    /// The format for this platform and kind: a `<platform>.key_format.<kind>`
    /// fact with a `format` object in the knowledge base, else the built-in one.
    pub fn for_kind(platform: &str, kind: &str) -> Self {
        kb_root()
            .and_then(|k| kb_file(&k, platform, "facts").ok().flatten())
            .and_then(|t| Self::from_facts(&t, platform, kind))
            .unwrap_or_else(|| Self::builtin(platform, kind))
    }
    fn from_facts(text: &str, platform: &str, kind: &str) -> Option<Self> {
        let id = format!("{platform}.key_format.{kind}");
        let facts: Vec<Value> = serde_json::from_str(text).ok()?;
        let fact = facts.into_iter().find(|f| f["id"] == id.as_str())?;
        let f: Self = serde_json::from_value(fact["format"].clone()).ok()?;
        let known = matches!(f.charset.as_str(), "hex" | "alnum" | "base64url" | "token" | "printable");
        (known && (4..=f.max_length).contains(&f.min_length) && f.max_length <= 2048).then_some(f)
    }
    fn fits(&self, v: &str) -> bool {
        let n = v.chars().count();
        let chars = match self.charset.as_str() {
            "hex" => v.chars().all(|c| c.is_ascii_hexdigit()),
            "alnum" => v.chars().all(|c| c.is_ascii_alphanumeric()),
            "base64url" => v.chars().all(|c| c.is_ascii_alphanumeric() || "-_=".contains(c)),
            "token" => v.chars().all(|c| c.is_ascii_alphanumeric() || "-_.=+/".contains(c)),
            _ => v.chars().all(|c| c.is_ascii_graphic() || c == ' '),
        };
        (self.min_length..=self.max_length).contains(&n) && self.prefix.as_deref().is_none_or(|p| v.starts_with(p)) && chars
    }
}

/// The one answer for every refused copy (no text, the wrong length, prefix or
/// characters): it never says which rule failed, so it says nothing about what
/// the clipboard holds.
pub const REFUSED: &str = "The clipboard does not hold this kind of key. Nothing was stored. Copy the key again with the site's own Copy button, or store it with secret_prompt.";
/// Refused copies allowed in one setup message.
pub const MAX_FAILED_CAPTURES: u32 = 3;

fn valid_kind(kind: &str) -> bool {
    (1..=40).contains(&kind.len()) && kind.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn target_for(platform: &str, kind: &str, public_id: Option<&str>) -> Result<Target> {
    ensure!(valid_platform(platform), "Choose youtube, linkedin, instagram or tiktok.");
    ensure!(valid_kind(kind), "Name the kind of secret in lower case, like client_secret or api_key.");
    if kind == "client_secret" {
        let id = public_id.map(str::trim).filter(|s| !s.is_empty()).context("An app's client secret is stored with its public app ID: pass public_id (shown on the same page).")?;
        ensure!(id.len() < 256 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b)), "That public app ID has characters an app ID does not have.");
        return Ok(Target::Build { platform: platform.to_owned(), public_id: id.to_owned() });
    }
    ensure!(!matches!(kind, "access" | "refresh" | "access_token" | "refresh_token"), "Account sign-ins are stored by Connect (connect_start), never captured.");
    Ok(Target::Setup { platform: platform.to_owned(), kind: kind.to_owned() })
}

/// One item stored during setup: its name and date, never its value (§7: the view lists them, with Delete).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Stored {
    pub platform: String,
    pub kind: String,
    /// The Credential Manager target.
    pub target: String,
    /// The public app ID it belongs to, for an app registration.
    #[serde(default)]
    pub public_id: Option<String>,
    pub stored_ms: u64,
    /// "clipboard" or "dialog".
    pub how: String,
}
fn ledger_path(root: &Path) -> PathBuf {
    root.join("stored.json")
}
pub fn stored(root: &Path) -> Vec<Stored> {
    fs::read_to_string(ledger_path(root)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}
fn record(root: &Path, item: Stored) -> Result<()> {
    let mut all = stored(root);
    all.retain(|s| s.target != item.target);
    all.push(item);
    fs::create_dir_all(root)?;
    rw_core::project::write(&ledger_path(root), &all)
}
/// Delete a stored item from Credential Manager and from the list.
pub fn delete_stored(root: &Path, store: &dyn SecretStore, target: &str) -> Result<()> {
    let mut all = stored(root);
    ensure!(all.iter().any(|s| s.target == target), "That item is not in the list of setup secrets.");
    store.remove(target)?;
    all.retain(|s| s.target != target);
    rw_core::project::write(&ledger_path(root), &all)
}

fn keep(root: &Path, store: &dyn SecretStore, target: Target, value: &Sensitive, how: &str) -> Result<Stored> {
    let v = value.trimmed();
    let name = store.put(&target, v)?;
    remember(v);
    let (platform, kind, public_id) = match target {
        Target::Build { platform, public_id } => (platform, "client_secret".to_owned(), Some(public_id)),
        Target::Setup { platform, kind } => (platform, kind, None),
    };
    let item = Stored { platform, kind, target: name, public_id, stored_ms: now_ms(), how: how.into() };
    record(root, item.clone())?;
    Ok(item)
}

/// What one setup message has done so far (the setup tools' channel lives for one message).
#[derive(Default)]
pub struct Message {
    /// Refused clipboard copies; after [`MAX_FAILED_CAPTURES`] the clipboard is not read again.
    pub failed_captures: u32,
}

/// `secret_capture_clipboard`: after the agent clicked a site's Copy button.
/// Everything is checked before the clipboard is read; then the value must fit
/// the app's own format for this platform and kind. It is stored and the
/// clipboard cleared. Answers the stored item's name, never the value.
#[allow(clippy::too_many_arguments)]
pub fn capture(root: &Path, chat: &SetupChat, host: &dyn Host, clipboard: &mut dyn Clipboard, store: &dyn SecretStore, message: &mut Message, platform: &str, kind: &str, public_id: Option<&str>) -> Result<Value> {
    let target = target_for(platform, kind, public_id)?;
    ensure!(
        message.failed_captures < MAX_FAILED_CAPTURES,
        "The clipboard was refused {MAX_FAILED_CAPTURES} times in this message, so Reelwright will not read it again until the user sends another message. Ask the user to store the key with secret_prompt instead."
    );
    may_replace(host, chat, store, &target, platform)?;
    let format = Format::for_kind(platform, kind);
    let value = match clipboard.read() {
        Ok(Some(v)) if format.fits(v.trimmed()) => v,
        Ok(_) => {
            // Not stored, and the clipboard is left as it was: it may be something else the user copied.
            message.failed_captures += 1;
            bail!(REFUSED);
        }
        Err(e) => return Err(e),
    };
    // From here the clipboard is cleared on every path, a failed store included.
    let mut wipe = Wipe { clipboard, value: value.trimmed(), done: None };
    let item = keep(root, store, target, &value, "clipboard")?;
    let (cleared, history) = wipe.now();
    Ok(json!({
        "ok": true,
        "stored": item.target,
        "platform": item.platform,
        "kind": item.kind,
        "public_id": item.public_id,
        "clipboard": if cleared { "cleared" } else { "could not be cleared: ask the user to copy something else over it" },
        "clipboard_history": match history {
            History::Off => "off",
            History::Removed => "removed",
            History::MayHoldCopy => "may_hold_copy",
        },
        "said": "Stored in Windows Credential Manager on this PC. The value was not shared with you.",
    }))
}

/// A confirmation card of the app's own (not the agent's `handoff`): true only on its Confirm button.
fn confirm(host: &dyn Host, chat: &SetupChat, platform: &str, text: String) -> Result<bool> {
    let card = Handoff { id: call_id(), chat: chat.id.clone(), platform: Some(platform.to_owned()), step: None, instructions: text, wait: true, confirm: Some("Confirm".into()) };
    Ok(host.handoff(&card)? == "done")
}

/// Never overwrite a stored item silently: the user confirms which one is replaced first.
fn may_replace(host: &dyn Host, chat: &SetupChat, store: &dyn SecretStore, target: &Target, platform: &str) -> Result<()> {
    if let Some(what) = store.existing(target)? {
        let text = format!("A setup chat wants to store a new value in place of {what}. The one stored now will be replaced and stop being used. Confirm to replace it.");
        ensure!(confirm(host, chat, platform, text)?, "The user kept the stored item: nothing was replaced or read. Ask in the chat what they would like to do.");
    }
    Ok(())
}

/* ------------------------------------------------------------ the app's side of the tools */

/// A "Your turn" card a setup chat raises (`handoff`).
#[derive(Debug, Clone, Serialize)]
pub struct Handoff {
    pub id: String,
    pub chat: String,
    pub platform: Option<String>,
    pub step: Option<String>,
    pub instructions: String,
    /// The agent waits for Done or Cancel.
    pub wait: bool,
    /// A confirmation the app itself asks for (never the agent's `handoff`):
    /// the word on its button, which takes Done's place.
    pub confirm: Option<String>,
}
/// The app's own masked dialog (`secret_prompt`).
#[derive(Debug, Clone, Serialize)]
pub struct SecretAsk {
    pub id: String,
    pub chat: String,
    pub platform: String,
    pub kind: String,
    pub purpose: String,
}

/// What only the app can do: show cards and dialogs in the Socials view, read
/// the accounts Publish uses, run Connect.
pub trait Host: Sync {
    /// The platform's route and connected accounts (names and expiry only).
    fn platform_status(&self, platform: &str) -> Result<Value>;
    /// A checklist step changed: the view reads it again.
    fn checklist_changed(&self, platform: &str);
    /// Show a "Your turn" card; with `wait`, block until Done ("done") or Cancel ("cancelled").
    fn handoff(&self, card: &Handoff) -> Result<&'static str>;
    /// Run the app's own Connect (the platform's sign-in page); the token stays in Credential Manager.
    fn connect(&self, platform: &str) -> Result<Value>;
    /// Show the masked dialog and wait for the user's value (None: cancelled).
    fn prompt_secret(&self, ask: &SecretAsk) -> Result<Option<Sensitive>>;
    /// An item was stored: the view lists it.
    fn stored(&self, item: &Stored);
    /// The chat's message ended: its open cards and dialogs close as cancelled.
    fn cancel(&self, chat: &str);
    /// Add the connected accounts' sign-ins to the redaction list ([`remember_all`]); may finish later.
    fn preload_redaction(&self) {}
    /// The app's version, as its installer and update check name it (tauri.conf.json's), for drift reports. Not this
    /// crate's Cargo version: the workspace's 0.0.1, which no release uses.
    fn app_version(&self) -> String;
}

fn s<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args[key].as_str().map(str::trim).filter(|v| !v.is_empty())
}
fn need<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    s(args, key).with_context(|| format!("Pass {key}."))
}
fn platform_arg(args: &Value) -> Result<&str> {
    let p = need(args, "platform")?;
    ensure!(valid_platform(p), "Choose youtube, linkedin, instagram or tiktok.");
    Ok(p)
}
fn short(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}
fn call_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(now_ms());
    format!("{:x}{:08x}", now_ms(), h.finish() as u32)
}

fn kb() -> Result<PathBuf> {
    kb_root().context("The setup knowledge base is not on this computer yet. Use the platforms' own documentation, and say so.")
}

fn kb_index() -> Result<Value> {
    let k = kb()?;
    let index = kb_file(&k, "", "index")?.and_then(|t| serde_json::from_str::<Value>(&t).ok());
    let mut platforms = serde_json::Map::new();
    for p in PLATFORMS {
        let have: Vec<&str> = FILES.iter().filter(|(_, n)| k.join(p).join(n).is_file()).map(|(key, _)| *key).collect();
        platforms.insert(p.into(), json!({"files": have, "verified_at": socials::verified_at(&k, p)}));
    }
    Ok(json!({"ok": true, "readme": kb_file(&k, "", "readme")?, "index": index, "platforms": platforms,
        "note": "Read a file with kb_read(platform, file). Files: playbook (guided steps), manual (do it yourself), explainer (why), ui-notes, errors, changelog, facts."}))
}

fn kb_read(args: &Value) -> Result<Value> {
    let k = kb()?;
    let platform = s(args, "platform").unwrap_or("");
    let file = need(args, "file")?;
    let text = kb_file(&k, platform, file)?;
    Ok(match text {
        Some(t) => json!({"ok": true, "platform": platform, "file": file, "text": short(&t, 200_000)}),
        None => json!({"ok": false, "message": format!("There is no {file} for {} yet.", if platform.is_empty() { "the knowledge base" } else { platform })}),
    })
}

fn kb_search(args: &Value) -> Result<Value> {
    let k = kb()?;
    let q = need(args, "q")?.to_lowercase();
    let terms: Vec<&str> = q.split_whitespace().collect();
    ensure!(!terms.is_empty() && q.len() <= 200, "Search for a few words.");
    let only = s(args, "platform");
    let mut hits = Vec::new();
    let mut files: Vec<(String, String, Option<String>)> = Vec::new();
    if only.is_none() {
        files.push((String::new(), "readme".into(), kb_file(&k, "", "readme")?));
    }
    for p in PLATFORMS.iter().filter(|p| only.is_none_or(|o| o == **p)) {
        for (key, _) in FILES {
            files.push((p.to_string(), key.to_string(), kb_file(&k, p, key)?));
        }
    }
    for (platform, file, text) in files {
        let Some(text) = text else { continue };
        for (i, line) in text.lines().enumerate() {
            let low = line.to_lowercase();
            if terms.iter().all(|t| low.contains(t)) {
                hits.push(json!({"platform": platform, "file": file, "line": i + 1, "text": short(line.trim(), 300)}));
                if hits.len() >= 40 {
                    return Ok(json!({"ok": true, "hits": hits, "more": true}));
                }
            }
        }
    }
    Ok(json!({"ok": true, "hits": hits}))
}

fn drift(root: &Path, chat: &SetupChat, host: &dyn Host, args: &Value) -> Result<Value> {
    let platform = platform_arg(args)?;
    let observed = need(args, "observed")?;
    ensure!(observed.chars().count() <= 2000, "Keep the report under 2000 characters.");
    let dir = socials::workspace(root, &chat.id)?.join("drift");
    fs::create_dir_all(&dir)?;
    let report = json!({
        "platform": platform,
        "step": s(args, "step"),
        "observed": observed,
        "expected": s(args, "expected").map(|e| short(e, 2000)),
        "url": s(args, "url").map(|u| short(u, 500)),
        "at_ms": now_ms(),
        "app_version": host.app_version(),
    });
    let name = format!("drift-{}-{}.json", platform, now_ms());
    rw_core::project::write(&dir.join(&name), &report)?;
    Ok(json!({"ok": true, "saved": format!("drift/{name}"), "said": "Saved for the next knowledge-base update. Keep personal details (names, emails, handles) out of drift reports."}))
}

/// Answer one setup tool call.
#[allow(clippy::too_many_arguments)]
pub fn dispatch(root: &Path, chat: &SetupChat, host: &dyn Host, store: &dyn SecretStore, clipboard: &mut dyn Clipboard, message: &mut Message, command: &str, args: &Value) -> Result<Value> {
    match command {
        "kb_index" => kb_index(),
        "kb_read" => kb_read(args),
        "kb_search" => kb_search(args),
        "platform_status" => {
            let p = platform_arg(args)?;
            let mut status = host.platform_status(p)?;
            let guide = socials::guide(p)?;
            status["checklist"] = json!(guide.steps.iter().map(|st| json!({"step": st.id, "text": st.text, "who": st.who, "state": guide.checks.get(&st.id).map(|c| c.state.as_str()).unwrap_or("todo")})).collect::<Vec<_>>());
            status["stored"] = json!(stored(root).into_iter().filter(|x| x.platform == p).map(|x| json!({"kind": x.kind, "name": x.target, "stored_ms": x.stored_ms})).collect::<Vec<_>>());
            status["verified_at"] = json!(guide.verified_at);
            status["ok"] = json!(true);
            Ok(status)
        }
        "checklist_set" => {
            let p = platform_arg(args)?;
            let id = socials::set_check(root, p, need(args, "step")?, need(args, "state")?, s(args, "note").unwrap_or(""))?;
            host.checklist_changed(p);
            Ok(json!({"ok": true, "step": id}))
        }
        "handoff" => {
            let instructions = need(args, "instructions")?;
            ensure!(instructions.chars().count() <= 1200, "Keep the instructions under 1200 characters.");
            let platform = s(args, "platform").map(str::to_owned);
            if let Some(p) = &platform {
                ensure!(valid_platform(p), "Choose youtube, linkedin, instagram or tiktok.");
            }
            let card = Handoff { id: call_id(), chat: chat.id.clone(), platform, step: s(args, "step").map(|v| short(v, 200)), instructions: instructions.to_owned(), wait: args["wait"].as_bool().unwrap_or(true), confirm: None };
            let answer = host.handoff(&card)?;
            Ok(json!({"ok": true, "answer": answer, "said": match answer {
                "done" => "The user pressed Done.",
                "cancelled" => "The user cancelled this step. Ask in the chat what they would like to do.",
                _ => "The card is showing; carry on.",
            }}))
        }
        "connect_start" => {
            let p = platform_arg(args)?;
            // The agent may ask for Connect; only the user's Confirm opens the sign-in page.
            if !confirm(host, chat, p, format!("Reelwright will open {}'s sign-in page. You click Allow.", socials::platform_name(p)))? {
                return Ok(json!({"ok": false, "answer": "cancelled", "said": "The user did not confirm, so the sign-in page was not opened. Ask in the chat what they would like to do."}));
            }
            let mut out = host.connect(p)?;
            out["ok"] = json!(true);
            out["said"] = json!("Connected. The sign-in token stays in Windows Credential Manager; it is not shared with you.");
            Ok(out)
        }
        "secret_capture_clipboard" => {
            let p = platform_arg(args)?;
            // The format is the app's own; a supplied one is refused before the clipboard is read.
            ensure!(args["expect"].is_null(), "Do not pass expect: Reelwright checks each kind of key against its own format.");
            capture(root, chat, host, clipboard, store, message, p, need(args, "kind")?, s(args, "public_id")).inspect(|out| {
                if let Some(item) = stored(root).into_iter().filter(|x| x.platform == p).max_by_key(|x| x.stored_ms) {
                    host.stored(&item);
                }
                if out["clipboard_history"] == "may_hold_copy" {
                    let note = Handoff {
                        id: call_id(),
                        chat: chat.id.clone(),
                        platform: Some(p.to_owned()),
                        step: None,
                        instructions: "Key stored. Windows clipboard history is on and may still hold a copy: press Win+V and delete it there.".into(),
                        wait: false,
                        confirm: None,
                    };
                    let _ = host.handoff(&note);
                }
            })
        }
        "secret_prompt" => {
            let p = platform_arg(args)?;
            let kind = need(args, "kind")?;
            let target = target_for(p, kind, s(args, "public_id"))?;
            may_replace(host, chat, store, &target, p)?;
            let ask = SecretAsk { id: call_id(), chat: chat.id.clone(), platform: p.into(), kind: kind.into(), purpose: short(need(args, "purpose")?, 400) };
            match host.prompt_secret(&ask)? {
                None => Ok(json!({"ok": false, "answer": "cancelled", "said": "The user closed the dialog. Nothing was stored."})),
                Some(value) => {
                    ensure!(!value.trimmed().is_empty() && !value.trimmed().chars().any(char::is_control), "The dialog was empty. Nothing was stored.");
                    let item = keep(root, store, target, &value, "dialog")?;
                    host.stored(&item);
                    Ok(json!({"ok": true, "stored": item.target, "said": "Stored in Windows Credential Manager on this PC. The value was not shared with you."}))
                }
            }
        }
        "kb_report_drift" => drift(root, chat, host, args),
        other => bail!("{other} is not a setup tool."),
    }
}

#[derive(Deserialize)]
struct Call {
    id: String,
    command: String,
    #[serde(default)]
    args: Value,
    /// The message's token (`RW_SETUP_TOKEN`), which rw-agent-mcp got from the app.
    #[serde(default)]
    token: String,
}

/// Equal, in time that does not depend on where they differ.
fn same_token(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

/// Answer the setup tools' calls in `channel` until `stop` is set. A request
/// without this message's `token` is dropped unanswered: only the rw-agent-mcp
/// the app started for this message can call the tools.
#[allow(clippy::too_many_arguments)]
pub fn serve(channel: &Path, token: &str, root: &Path, chat: &SetupChat, host: &dyn Host, store: &dyn SecretStore, clipboard: &mut dyn Clipboard, stop: &AtomicBool) {
    let request = channel.join("setup-request.json");
    let result = channel.join("setup-result.json");
    let mut message = Message::default();
    preload(root, store, host);
    while !stop.load(Ordering::Acquire) {
        let Ok(bytes) = fs::read(&request) else {
            std::thread::sleep(Duration::from_millis(80));
            continue;
        };
        let _ = fs::remove_file(&request);
        let Ok(call) = serde_json::from_slice::<Call>(&bytes) else { continue };
        if token.is_empty() || !same_token(&call.token, token) {
            continue;
        }
        let mut answer = if TOOLS.contains(&call.command.as_str()) {
            dispatch(root, chat, host, store, clipboard, &mut message, &call.command, &call.args).unwrap_or_else(|e| json!({"ok": false, "message": e.to_string()}))
        } else {
            json!({"ok": false, "message": "That is not a setup tool."})
        };
        redact_value(&mut answer);
        let reply = json!({"id": call.id, "result": answer});
        let written = (|| -> Result<()> {
            let mut f = tempfile::NamedTempFile::new_in(channel)?;
            serde_json::to_writer(&mut f, &reply)?;
            f.flush()?;
            f.persist_noclobber(&result).map_err(|e| e.error)?;
            Ok(())
        })();
        if written.is_err() {
            std::thread::sleep(Duration::from_millis(80));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// A value shaped like a key, made up for the test.
    const VALUE: &str = "fixture-0123456789abcdef-not-a-real-key";
    const PROMPTED: &str = "fixture-typed-in-the-dialog-42";

    struct FakeClipboard(Option<String>, bool);
    impl Clipboard for FakeClipboard {
        fn read(&mut self) -> Result<Option<Sensitive>> {
            Ok(self.0.clone().map(Sensitive::new))
        }
        fn clear(&mut self) -> Result<()> {
            self.0 = None;
            self.1 = true;
            Ok(())
        }
    }
    #[derive(Default)]
    struct FakeStore(Mutex<Vec<(String, String)>>);
    impl SecretStore for FakeStore {
        fn put(&self, target: &Target, value: &str) -> Result<String> {
            let name = match target {
                Target::Build { platform, .. } => format!("Reelwright/build/{platform}-client-secret"),
                Target::Setup { platform, kind } => format!("DeloresAI/Reelwright/Publishing/v1/setup-{platform}-{kind}"),
            };
            self.0.lock().unwrap().push((name.clone(), value.to_owned()));
            Ok(name)
        }
        fn remove(&self, target: &str) -> Result<()> {
            self.0.lock().unwrap().retain(|(n, _)| n != target);
            Ok(())
        }
    }
    /// Everything the app would show or log, as text.
    #[derive(Default)]
    struct FakeHost(Mutex<Vec<String>>);
    impl Host for FakeHost {
        fn platform_status(&self, platform: &str) -> Result<Value> {
            Ok(json!({"platform": platform}))
        }
        fn checklist_changed(&self, platform: &str) {
            self.0.lock().unwrap().push(platform.to_owned());
        }
        fn handoff(&self, card: &Handoff) -> Result<&'static str> {
            self.0.lock().unwrap().push(serde_json::to_string(card)?);
            Ok("done")
        }
        fn connect(&self, platform: &str) -> Result<Value> {
            Ok(json!({"platform": platform, "account": "Test channel"}))
        }
        fn prompt_secret(&self, ask: &SecretAsk) -> Result<Option<Sensitive>> {
            self.0.lock().unwrap().push(serde_json::to_string(ask)?);
            Ok(Some(Sensitive::new(PROMPTED.to_owned())))
        }
        fn stored(&self, item: &Stored) {
            self.0.lock().unwrap().push(serde_json::to_string(item).unwrap());
        }
        fn cancel(&self, chat: &str) {
            self.0.lock().unwrap().push(chat.to_owned());
        }
        fn app_version(&self) -> String {
            "9.8.7".into()
        }
    }
    fn chat() -> SetupChat {
        SetupChat { id: "setup-test-1".into(), platform: Some("linkedin".into()), title: "Set up LinkedIn".into(), provider: "claude".into(), created_ms: 1, archived: false, turns: 0, last_ms: 1 }
    }

    /// The clipboard path end to end, as the agent sees it: the call goes in
    /// through the MCP channel and only the stored item's name comes back. The
    /// value reaches Credential Manager and nothing else: not the tool answer,
    /// the app's events, the list of stored items, a turn record or an event.
    #[test]
    fn a_captured_value_never_reaches_the_agent_or_the_logs() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Setup");
        let channel = tmp.path().join("channel");
        fs::create_dir_all(&channel).unwrap();
        let (host, store, stop) = (FakeHost::default(), FakeStore::default(), AtomicBool::new(false));
        let mut clipboard = FakeClipboard(Some(format!("  {VALUE}\n")), false);
        let call = json!({"id": "c1", "token": "fixture-token", "command": "secret_capture_clipboard", "args": {
            "platform": "linkedin", "kind": "client_secret", "public_id": "fixture-app-id"}});
        fs::write(channel.join("setup-request.json"), call.to_string()).unwrap();
        let answer = std::thread::scope(|s| {
            let serving = s.spawn(|| serve(&channel, "fixture-token", &root, &chat(), &host, &store, &mut clipboard, &stop));
            let path = channel.join("setup-result.json");
            let start = std::time::Instant::now();
            while !path.exists() && start.elapsed() < Duration::from_secs(10) {
                std::thread::sleep(Duration::from_millis(20));
            }
            let text = fs::read_to_string(&path).unwrap();
            stop.store(true, Ordering::Release);
            serving.join().unwrap();
            text
        });
        // Stored, under the agreed target, bound to the public app ID; the clipboard is empty.
        assert_eq!(store.0.lock().unwrap().as_slice(), [("Reelwright/build/linkedin-client-secret".to_owned(), VALUE.to_owned())]);
        assert!(clipboard.1 && clipboard.0.is_none());
        let reply: Value = serde_json::from_str(&answer).unwrap();
        assert_eq!(reply["result"]["stored"], "Reelwright/build/linkedin-client-secret");
        assert_eq!(reply["result"]["clipboard"], "cleared");
        // Nowhere else.
        assert!(!answer.contains(VALUE), "the tool answer holds the value");
        assert!(host.0.lock().unwrap().iter().all(|line| !line.contains(VALUE)), "an app event holds the value");
        assert!(!fs::read_to_string(root.join("stored.json")).unwrap().contains(VALUE), "the stored list holds the value");
        assert_eq!(stored(&root)[0].public_id.as_deref(), Some("fixture-app-id"));
        // Should the value turn up in a message or a step anyway, it is redacted before it is recorded or shown.
        let mut event = json!({"event": "message", "text": format!("I see {VALUE} on the page"), "nested": [VALUE]});
        redact_value(&mut event);
        assert!(!event.to_string().contains(VALUE));
        let mut turn = crate::harness::Turn { request_id: "r1".into(), chat: String::new(), provider: "claude".into(), text: format!("my key is {VALUE}"), reply: VALUE.into(), status: "done".into(), detail: String::new(), started_ms: 1, version: None, artifacts: vec![], steps: vec![], edit: None };
        let place = crate::socials::SetupPlace { folder: tmp.path().into(), platform: None, args: vec![], token: None };
        crate::harness::Place::redact_turn(&place, &mut turn);
        assert!(!serde_json::to_string(&turn).unwrap().contains(VALUE));
    }

    /// A copy that does not fit the app's own format is refused with one and
    /// the same answer whatever the clipboard holds, so refusals reveal nothing
    /// about it; nothing is stored, the clipboard is left alone, a supplied
    /// format is refused before the clipboard is read, and after three refusals
    /// the clipboard is not read again in this message.
    #[test]
    fn every_wrong_copy_gets_the_same_refusal() {
        let tmp = tempfile::tempdir().unwrap();
        let (host, store) = (FakeHost::default(), FakeStore::default());
        let args = json!({"platform": "youtube", "kind": "client_secret", "public_id": "fixture-app-id"});
        let wrong = [None, Some(""), Some("short"), Some("Dear team, see attached notes"), Some("GOCSPX-but has spaces!"), Some("fixture-0123456789abcdef-no-prefix")];
        for copy in wrong {
            let mut clipboard = FakeClipboard(copy.map(str::to_owned), false);
            let err = dispatch(tmp.path(), &chat(), &host, &store, &mut clipboard, &mut Message::default(), "secret_capture_clipboard", &args).unwrap_err().to_string();
            assert_eq!(err, REFUSED, "{copy:?}");
            assert!(!clipboard.1);
        }
        assert!(store.0.lock().unwrap().is_empty());
        // The agent cannot choose the format to test against.
        let mut reads = FakeClipboard(Some("GOCSPX-fixture0123456789abcdefgh".into()), false);
        let steered = json!({"platform": "youtube", "kind": "client_secret", "public_id": "fixture-app-id", "expect": {"prefix": "G"}});
        assert_ne!(dispatch(tmp.path(), &chat(), &host, &store, &mut reads, &mut Message::default(), "secret_capture_clipboard", &steered).unwrap_err().to_string(), REFUSED);
        // Three refusals per message, then the clipboard is not read again, even holding the right key.
        let mut message = Message::default();
        let mut clipboard = FakeClipboard(Some("short".into()), false);
        for _ in 0..MAX_FAILED_CAPTURES {
            assert!(dispatch(tmp.path(), &chat(), &host, &store, &mut clipboard, &mut message, "secret_capture_clipboard", &args).is_err());
        }
        let err = dispatch(tmp.path(), &chat(), &host, &store, &mut reads, &mut message, "secret_capture_clipboard", &args).unwrap_err().to_string();
        assert_ne!(err, REFUSED);
        assert!(store.0.lock().unwrap().is_empty() && reads.0.is_some());
        // Account sign-ins come only from Connect.
        let grant = json!({"platform": "youtube", "kind": "refresh_token"});
        assert!(dispatch(tmp.path(), &chat(), &host, &store, &mut reads, &mut Message::default(), "secret_capture_clipboard", &grant).is_err());
    }

    /// A drift report names the app's version as the host gives it (the app's is tauri.conf.json's, 0.8.1 for 0.8.1),
    /// not rw-studio's Cargo version, the workspace's 0.0.1, which every report said before.
    #[test]
    fn a_drift_report_names_the_apps_version() {
        let tmp = tempfile::tempdir().unwrap();
        let (host, store) = (FakeHost::default(), FakeStore::default());
        let mut clipboard = FakeClipboard(None, false);
        let args = json!({"platform": "youtube", "step": "consent", "observed": "The consent screen has a new Data access tab."});
        let out = dispatch(tmp.path(), &chat(), &host, &store, &mut clipboard, &mut Message::default(), "kb_report_drift", &args).unwrap();
        let saved = out["saved"].as_str().unwrap();
        let report: Value = serde_json::from_slice(&fs::read(tmp.path().join(chat().id).join(saved)).unwrap()).unwrap();
        assert_eq!(report["app_version"], "9.8.7");
        assert_eq!(report["observed"], "The consent screen has a new Data access tab.");
    }

    /// The masked dialog's value goes to Credential Manager only.
    #[test]
    fn a_prompted_value_never_reaches_the_agent() {
        let tmp = tempfile::tempdir().unwrap();
        let (host, store) = (FakeHost::default(), FakeStore::default());
        let mut clipboard = FakeClipboard(None, false);
        let args = json!({"platform": "tiktok", "kind": "password", "purpose": "Choose a password for your new TikTok account"});
        let out = dispatch(tmp.path(), &chat(), &host, &store, &mut clipboard, &mut Message::default(), "secret_prompt", &args).unwrap();
        assert_eq!(out["stored"], "DeloresAI/Reelwright/Publishing/v1/setup-tiktok-password");
        assert!(!out.to_string().contains(PROMPTED));
        assert!(host.0.lock().unwrap().iter().all(|line| !line.contains(PROMPTED)));
        assert_eq!(store.0.lock().unwrap()[0].1, PROMPTED);
        assert_eq!(redact(&format!("typed {PROMPTED}")), "typed [stored secret]");
    }
}
