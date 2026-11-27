//! Proof-bound, browser-approved updates. Credentials never cross into the UI or disk.
//! Ported from CodaClauda 58712b2 (see docs/UPDATER.md, "Provenance"). Reelwright's
//! additions: the shared admission guard and sidecar stop before the handoff, an
//! anonymous automatic catalog check (discovery only), and its setting.
use crate::{
    update_helper, update_storage,
    update_verify::{self as verify, APP, Artifact, Envelope, Result, Verified},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tauri::{Emitter, Manager};
use tokio::io::AsyncWriteExt;
use zeroize::Zeroizing;

#[derive(Clone)]
pub struct UpdateState {
    inner: Arc<tokio::sync::Mutex<Inner>>,
    view: Arc<Mutex<Value>>,
    busy: Arc<AtomicBool>,
}
struct Inner {
    candidate: Option<Artifact>,
    authorization: Option<Authorization>,
    downloaded: Option<PathBuf>,
}
struct Authorization {
    request_id: String,
    verifier: Zeroizing<String>,
    expires: DateTime<Utc>,
    next_poll: Instant,
    grant: Option<Grant>,
    verified: Option<Verified>,
}
struct Grant {
    secret: Zeroizing<String>,
    expires: DateTime<Utc>,
}
impl Default for UpdateState {
    fn default() -> Self {
        Self {
            inner: Arc::new(tokio::sync::Mutex::new(Inner {
                candidate: None,
                authorization: None,
                downloaded: None,
            })),
            view: Arc::new(Mutex::new(
                json!({"ok":true,"status":"idle","current_version":verify::installed_version(),"available_version":null,"checked_at":null,"message":"Check for an approved Reelwright update."}),
            )),
            busy: Arc::new(AtomicBool::new(false)),
        }
    }
}
impl UpdateState {
    fn set(&self, status: &str, message: &str, extra: Value) {
        if let Ok(mut view) = self.view.lock() {
            view["ok"] = json!(status != "error");
            view["status"] = json!(status);
            view["message"] = json!(message);
            if let Some(fields) = extra.as_object() {
                for (k, v) in fields {
                    view[k] = v.clone();
                }
            }
        }
    }
    /// The verified installer and its approval are still usable: no handoff was attempted.
    async fn still_installable(&self) -> bool {
        let inner = self.inner.lock().await;
        inner.downloaded.as_ref().is_some_and(|t| !t.with_file_name("plan.json").exists())
            && inner.authorization.as_ref().is_some_and(|a| a.expires > Utc::now())
    }
    /// Show an operation's refusal.
    async fn failed(&self, operation: &str, message: &str) {
        let reapprove = {
            let inner = self.inner.lock().await;
            inner.candidate.is_some() && inner.authorization.is_none() && inner.downloaded.is_none()
        };
        if operation == "install" && self.still_installable().await {
            // Refused before any handoff (work still running, a program in use):
            // the verified download and the approval stay; Install can be chosen again.
            self.set("ready", message, json!({}));
        } else if operation == "install" && reapprove {
            // Too little time was left on the approval (`handoff_time`): the
            // release stays selected, and the next step is a new approval.
            self.set(
                "available",
                message,
                json!({"verification_code":null,"verification_uri":null,"expires_at":null,"progress_bytes":null}),
            );
        } else {
            self.set(
                "error",
                message,
                json!({"verification_code":null,"verification_uri":null}),
            );
            return;
        }
        if let Ok(mut view) = self.view.lock() {
            view["ok"] = json!(false);
        }
    }
    fn status(&self) -> String {
        self.view
            .lock()
            .ok()
            .and_then(|v| v["status"].as_str().map(str::to_owned))
            .unwrap_or_else(|| "error".into())
    }
    fn snapshot(&self) -> Value {
        let mut value = self.view.lock().map(|v| v.clone()).unwrap_or_else(
            |_| json!({"ok":false,"status":"error","message":"Update state is unavailable."}),
        );
        value["busy"] = json!(self.busy.load(Ordering::SeqCst));
        value["last_update"] = update_helper::last_receipt().unwrap_or(Value::Null);
        // Windows setup from an update that may still be running (the
        // install-in-progress guard), in plain words, and whether the person
        // can now choose to continue past it.
        value["setup_guard"] = update_helper::guard_view().unwrap_or(Value::Null);
        // A correction of that receipt this window could not save yet.
        value["receipt_note"] = update_helper::receipt_note().map_or(Value::Null, Value::from);
        value
    }
}
pub fn root() -> Result<PathBuf> {
    let root = update_storage::state_root()
        .map_err(|_| "Application state is unavailable.")?;
    std::fs::create_dir_all(&root).map_err(|_| "Update storage is unavailable.")?;
    update_helper::plain(&root)?;
    Ok(root)
}
/// The fixed, anonymous identity every update request carries: product and
/// version only. No account, cookie, device or usage identifier is sent.
pub fn user_agent() -> String {
    format!("Reelwright/{} (+https://deloresai.com)", verify::installed_version())
}
pub fn client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(12))
        .timeout(Duration::from_secs(35))
        .user_agent(user_agent())
        .build()
        .map_err(|_| "Secure update transport is unavailable.".into())
}
const CATALOG: &str = "/api/v1/catalog/reelwright?acceptancePolicy=immutable-release";
pub async fn json_request(
    client: &reqwest::Client,
    path: &str,
    body: Option<Value>,
) -> Result<Value> {
    // Callers construct this path from fixed endpoints and validated 24-byte IDs.
    if !path.starts_with("/api/v1/") || path.contains(['\\', '#']) {
        return Err("Invalid update request.".into());
    }
    let origin = verify::origin();
    let req = if let Some(body) = body {
        client.post(format!("{origin}{path}")).json(&body)
    } else {
        client.get(format!("{origin}{path}"))
    };
    let mut response=req.header("Cache-Control","no-store").send().await.map_err(|_|"Marketplace connection failed. If authorization was being exchanged, request new browser approval.")?;
    let status = response.status();
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(
        |_| "Marketplace response was interrupted. Request new approval before another exchange.",
    )? {
        if bytes.len() + chunk.len() > 1_048_576 {
            return Err("Marketplace response exceeded its safe limit.".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    if !status.is_success() {
        // Never relay untrusted error text, request bodies, proof or response tokens.
        return Err(match status.as_u16(){
            401|403=>"Update authorization was refused. Request new browser approval.",
            404=>"This update request is unavailable. Request new browser approval.",
            409=>"The one-use authorization or release changed. Check for updates and explicitly approve a new request.",
            410=>"Update approval expired. Request new browser approval.",
            429=>"Marketplace is busy. Wait before explicitly requesting new approval.",
            500..=599=>"Marketplace verification is temporarily unavailable. No update was installed.",
            _=>"Marketplace returned an unsupported update response. No update was installed.",
        }.into());
    }
    serde_json::from_slice(&bytes)
        .map_err(|_| "Marketplace returned invalid update metadata.".into())
}
pub fn request_id(s: &str) -> bool {
    s.len() == 24 && verify::safe_id(s)
}
pub fn proof_valid(s: &str) -> bool {
    URL_SAFE_NO_PAD
        .decode(s)
        .is_ok_and(|v| v.len() == 32 && URL_SAFE_NO_PAD.encode(v) == s)
}
pub fn expiry(value: &Value, max_minutes: i64) -> Result<DateTime<Utc>> {
    let date = DateTime::parse_from_rfc3339(value.as_str().ok_or("Missing authorization expiry.")?)
        .map_err(|_| "Invalid authorization expiry.")?
        .with_timezone(&Utc);
    let now = Utc::now();
    // The Marketplace sets this from its own clock; outside the window, this
    // PC's clock is the likely cause (review of 69dfe16, P3).
    if date <= now
        || date > now + chrono::Duration::minutes(max_minutes) + chrono::Duration::seconds(30)
    {
        return Err(verify::CLOCK.into());
    }
    Ok(date)
}
fn envelope(value: &Value) -> Result<Envelope> {
    serde_json::from_value(value.clone())
        .map_err(|_| "Signed update authorization is missing or invalid.".into())
}
pub async fn revalidate(
    client: &reqwest::Client,
    id: &str,
    proof: &str,
    expected: &Artifact,
    root: &Path,
) -> Result<Verified> {
    if !request_id(id) || !proof_valid(proof) {
        return Err("Update proof is invalid.".into());
    }
    let v = json_request(
        client,
        &format!("/api/v1/native-updates/{id}/revalidate"),
        Some(json!({"codeVerifier":proof})),
    )
    .await?;
    if v["artifact"] != expected.raw {
        return Err("The approved release changed. Request new browser approval.".into());
    }
    expiry(&v["expiresAt"], 10)?;
    let verified = verify::verify(&envelope(&v["metadata"])?, expected, Utc::now())?;
    verify::persist(&verified, root, Utc::now())?;
    Ok(verified)
}
pub async fn action(app: &tauri::AppHandle, action: &str) -> Result<Value> {
    let state = app.state::<UpdateState>().inner().clone();
    if action == "status" {
        return Ok(state.snapshot());
    }
    if action == "open" {
        // Open the approval page again (the address already shown); nothing else changes.
        let uri = state
            .view
            .lock()
            .ok()
            .filter(|v| v["status"] == "awaiting_approval")
            .and_then(|v| v["verification_uri"].as_str().map(str::to_owned))
            .ok_or("There is no approval waiting in the browser.")?;
        update_helper::open_browser(&uri)?;
        return Ok(state.snapshot());
    }
    if action == "continue" {
        // The person's choice to go on past a setup whose end Reelwright
        // cannot establish, offered only after the bound (update_helper).
        update_helper::continue_past_guard()?;
        return Ok(state.snapshot());
    }
    if !["check", "authorize", "poll", "download", "install"].contains(&action) {
        return Err("Unsupported update operation.".into());
    }
    if state
        .busy
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Ok(state.snapshot());
    }
    let app = app.clone();
    let operation = action.to_owned();
    let worker = state.clone();
    tauri::async_runtime::spawn(async move {
        let result = if operation == "install" {
            install(&app, &worker).await
        } else {
            step(&worker, &operation).await
        };
        if let Err(message) = result {
            worker.failed(&operation, &message).await;
        }
        worker.busy.store(false, Ordering::SeqCst);
    });
    Ok(state.snapshot())
}
/// What a catalog read found, for Settings > Updates: the newest release this
/// copy can verify ("available"); else a newer Reelwright for this PC that it
/// cannot verify ("unverifiable", review of 69dfe16, P2: named with the
/// Marketplace page instead of "no newer release", never offered); else nothing newer.
fn found(state: &UpdateState, catalog: &Value, candidate: Option<&Artifact>) {
    let now = Utc::now();
    if let Some(a) = candidate {
        state.set(
            "available",
            "An approved stable release is available.",
            json!({"available_version":a.version,"total_bytes":a.size,"unverifiable_version":null,"marketplace_page":null,"checked_at":now}),
        );
    } else if let Some(version) = verify::newer_unverifiable(catalog, verify::installed_version()) {
        state.set(
            "unverifiable",
            &verify::unverifiable_message(&version),
            json!({"available_version":null,"total_bytes":null,"unverifiable_version":version,"marketplace_page":verify::MARKETPLACE_PAGE,"checked_at":now}),
        );
    } else {
        state.set(
            "current",
            "No newer approved stable release is available.",
            json!({"available_version":null,"total_bytes":null,"unverifiable_version":null,"marketplace_page":null,"checked_at":now}),
        );
    }
}
/// Check, authorize, poll and download: everything before the handoff. None of
/// it needs the app window, so the updater's loopback test drives it directly.
async fn step(state: &UpdateState, action: &str) -> Result<()> {
    let mut inner = state.inner.lock().await;
    let client = client()?;
    let root = root()?;
    match action {
        "check" => {
            inner.authorization = None;
            inner.downloaded = None;
            inner.candidate = None;
            state.set("checking","Checking approved stable releases.",json!({"available_version":null,"unverifiable_version":null,"marketplace_page":null,"verification_code":null,"verification_uri":null,"expires_at":null,"progress_bytes":null,"total_bytes":null}));
            let catalog = json_request(&client, CATALOG, None).await?;
            inner.candidate = verify::select(&catalog, verify::installed_version())?;
            found(state, &catalog, inner.candidate.as_ref());
        }
        "authorize" => {
            let candidate = inner
                .candidate
                .clone()
                .ok_or("Check for an approved update first.")?;
            // Every explicit authorize action starts fresh; uncertain exchanges are never retried.
            inner.authorization = None;
            inner.downloaded = None;
            let mut random = [0u8; 32];
            getrandom::fill(&mut random).map_err(|_| "Secure randomness is unavailable.")?;
            let verifier = Zeroizing::new(URL_SAFE_NO_PAD.encode(random));
            let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
            let reply=json_request(&client,"/api/v1/native-updates",Some(json!({"appId":APP,"artifactId":candidate.id,"codeChallenge":challenge,"codeChallengeMethod":"S256","acceptancePolicy":"immutable-release"}))).await?;
            let id = reply["requestId"]
                .as_str()
                .filter(|id| request_id(id))
                .ok_or("Marketplace returned an invalid request identity.")?
                .to_owned();
            let uri = format!("{}/native-updates/{id}", verify::origin());
            let code = reply["verificationCode"]
                .as_str()
                .filter(|s| {
                    s.len() == 9
                        && s.as_bytes()[4] == b'-'
                        && s.bytes()
                            .enumerate()
                            .all(|(i, b)| i == 4 || b.is_ascii_uppercase() || b.is_ascii_digit())
                })
                .ok_or("Marketplace returned an invalid approval code.")?;
            if reply["verificationUri"] != uri || reply["interval"] != 5 {
                return Err("Marketplace returned an unsupported approval destination.".into());
            }
            let expires = expiry(&reply["expiresAt"], 10)?;
            inner.authorization = Some(Authorization {
                request_id: id,
                verifier,
                expires,
                next_poll: Instant::now() + Duration::from_secs(5),
                grant: None,
                verified: None,
            });
            state.set(
                "awaiting_approval",
                "Compare this code in your browser, sign in, and approve the exact update.",
                json!({"verification_code":code,"verification_uri":uri,"expires_at":expires}),
            );
            if update_helper::open_browser(&uri).is_err() {
                state.set(
                    "awaiting_approval",
                    "Open the approval link in your browser and compare the code.",
                    json!({}),
                );
            }
        }
        "poll" => {
            let candidate = inner
                .candidate
                .clone()
                .ok_or("Check for an update first.")?;
            let auth = inner
                .authorization
                .as_mut()
                .ok_or("Request new browser approval.")?;
            if auth.verified.is_some() {
                return Ok(());
            }
            if auth.expires <= Utc::now() {
                inner.authorization = None;
                state.set(
                    "expired",
                    "Approval expired. Request new browser approval.",
                    json!({"verification_code":null,"verification_uri":null}),
                );
                return Ok(());
            }
            if Instant::now() < auth.next_poll {
                return Ok(());
            }
            auth.next_poll = Instant::now() + Duration::from_secs(5);
            let reply = match json_request(
                &client,
                &format!("/api/v1/native-updates/{}/poll", auth.request_id),
                Some(json!({"codeVerifier":auth.verifier.as_str()})),
            )
            .await
            {
                Ok(v) => v,
                Err(e) => {
                    inner.authorization = None;
                    return Err(e);
                }
            };
            match reply["status"].as_str() {
                Some("pending") => {}
                Some("denied" | "expired") => {
                    let status = reply["status"].as_str().unwrap();
                    inner.authorization = None;
                    state.set(status,"Browser approval was denied or expired. Request a new approval when ready.",json!({"verification_code":null,"verification_uri":null}));
                }
                Some("approved") => {
                    // Consume a successful response once; any validation error also destroys it.
                    let mut auth = inner.authorization.take().ok_or("Approval was lost.")?;
                    if reply["artifact"] != candidate.raw
                        || reply["downloadUrl"]
                            != format!(
                                "{}/api/v1/native-updates/{}/download",
                                verify::origin(),
                                auth.request_id
                            )
                    {
                        return Err("Approved update binding or download address changed.".into());
                    }
                    let grant = reply["downloadAuthorization"]
                        .as_str()
                        .filter(|s| proof_valid(s))
                        .ok_or("The download capability was invalid.")?;
                    let expires = expiry(&reply["downloadExpiresAt"], 5)?;
                    if expires > auth.expires {
                        return Err("Download capability outlives browser approval.".into());
                    }
                    let verified =
                        verify::verify(&envelope(&reply["metadata"])?, &candidate, Utc::now())?;
                    verify::persist(&verified, &root, Utc::now())?;
                    auth.grant = Some(Grant {
                        secret: Zeroizing::new(grant.to_owned()),
                        expires,
                    });
                    auth.verified = Some(verified);
                    inner.authorization = Some(auth);
                    state.set("approved","Browser approval verified. Download the approved installer before authorization expires.",json!({"verification_code":null,"verification_uri":null}));
                }
                _ => {
                    inner.authorization = None;
                    return Err("Marketplace returned an unsupported approval state.".into());
                }
            }
        }
        "download" => {
            let mut auth = inner
                .authorization
                .take()
                .ok_or("Request browser approval before downloading.")?;
            let verified = auth
                .verified
                .as_ref()
                .ok_or("Browser approval has not completed.")?;
            let grant = auth.grant.take().ok_or(
                "The one-use download was already attempted. Request new browser approval.",
            )?;
            if grant.expires <= Utc::now() || auth.expires <= Utc::now() {
                return Err("Download authorization expired. Request new browser approval.".into());
            }
            let mut random = [0u8; 16];
            getrandom::fill(&mut random).map_err(|_| "Secure randomness unavailable.")?;
            let session = root.join(format!("u-{}", verify::digest(&random)[..24].to_owned()));
            std::fs::create_dir(&session).map_err(|_| "Could not reserve update staging.")?;
            // This window's current attempt: never swept by it (update_helper::sweep_once).
            update_helper::own_session(&session);
            update_helper::plain(&session)?;
            let partial = session.join("installer.partial");
            let target = session.join(update_helper::STAGED_INSTALLER);
            state.set(
                "downloading",
                "Downloading the exact approved installer.",
                json!({"progress_bytes":0,"total_bytes":verified.artifact.size}),
            );
            let result = download(
                &client,
                &auth.request_id,
                &auth.verifier,
                &grant.secret,
                &verified.artifact,
                &partial,
                state,
            )
            .await;
            if let Err(e) = result {
                let _ = std::fs::remove_file(&partial);
                return Err(e);
            }
            std::fs::rename(&partial, &target)
                .map_err(|_| "Verified download could not be finalized.")?;
            inner.downloaded = Some(target);
            inner.authorization = Some(auth);
            state.set("ready","Installer verified. Install update opens ordinary Windows setup and closes Reelwright after a safe handoff.",json!({}));
        }
        _ => return Err("Unsupported updater operation.".into()),
    }
    Ok(())
}
/// The least time left on the browser approval when this window hands off
/// to its helper (review of 69dfe16, P3). After READY the app closes, and the
/// helper waits for it, asks the Marketplace again and rechecks the
/// installer before setup; with an approval that expires meanwhile it would
/// refuse after the app has closed. Judgement: those steps take seconds.
const HANDOFF_MARGIN_SECONDS: i64 = 180;
/// The words when less is left.
const REAPPROVE: &str = "Less than 3 minutes are left on this browser approval, too little to hand the update to Windows setup safely. Approve the update in your browser again, then download and install it. Nothing was installed.";
/// Whether the approval leaves enough time to hand off. With too little, the
/// approval and the download staged under it are let go (its session folder
/// removed unless a handoff already used it), so the next step is a new
/// approval of the same release.
fn handoff_time(inner: &mut Inner, now: DateTime<Utc>) -> Result<()> {
    let expires = inner
        .authorization
        .as_ref()
        .ok_or("Approval expired. Request new browser approval.")?
        .expires;
    if expires <= now {
        return Err("Approval expired. Request new browser approval.".into());
    }
    if expires - now >= chrono::Duration::seconds(HANDOFF_MARGIN_SECONDS) {
        return Ok(());
    }
    inner.authorization = None;
    if let Some(session) = inner.downloaded.take().and_then(|t| t.parent().map(Path::to_path_buf)) {
        if !session.join("plan.json").exists() {
            let _ = std::fs::remove_dir_all(&session);
        }
    }
    Err(REAPPROVE.into())
}
/// The handoff: close work admission (refused, with what is running, while
/// any job runs), stop this window's own sidecars, refuse while anything else
/// holds Reelwright's programs, revalidate, then hand off to the staged helper.
async fn install(app: &tauri::AppHandle, state: &UpdateState) -> Result<()> {
    update_helper::normal_context()?;
    let mut inner = state.inner.lock().await;
    let client = client()?;
    let root = root()?;
    let candidate = inner
        .candidate
        .as_ref()
        .ok_or("No approved update selected.")?
        .clone();
    let target = inner
        .downloaded
        .as_ref()
        .ok_or("Download and verify the update first.")?
        .clone();
    handoff_time(&mut inner, Utc::now())?;
    let mut hold =
        update_storage::ADMISSION.close(|| update_storage::running_work(app))?;
    let executable = std::env::current_exe().map_err(|_| "Application location unavailable.")?;
    let install_dir = update_helper::plain(
        executable
            .parent()
            .ok_or("The existing installation directory is unavailable.")?,
    )?;
    update_helper::stop_own_sidecars(&install_dir);
    let in_use = update_helper::holders(&install_dir, Some(std::process::id()))?;
    if !in_use.is_empty() {
        return Err(update_helper::in_use_message(&in_use));
    }
    let auth = inner
        .authorization
        .as_ref()
        .ok_or("Approval expired. Request new browser approval.")?;
    let verified =
        revalidate(&client, &auth.request_id, &auth.verifier, &candidate, &root).await?;
    // Revalidation can take a while: the margin again, just before the handoff.
    handoff_time(&mut inner, Utc::now())?;
    let auth = inner
        .authorization
        .as_ref()
        .ok_or("Approval expired. Request new browser approval.")?;
    // The helper takes the admission lock itself before READY; this window's
    // gate stays closed. A failed handoff drops `hold` and reopens admission.
    hold.release_lock();
    update_helper::start(
        &target,
        &verified,
        &auth.request_id,
        &auth.verifier,
        auth.expires,
    )
    .await?;
    state.set("installing","Reelwright is closing. Follow Windows setup. Setup replaces Reelwright's programs only; it is not meant to touch your films, components, settings or accounts.",json!({}));
    inner.authorization = None;
    // The helper confirmed READY: this window never admits work again while it exits.
    hold.keep_closed();
    app.exit(0);
    Ok(())
}
async fn download(
    client: &reqwest::Client,
    id: &str,
    proof: &str,
    grant: &str,
    a: &Artifact,
    path: &Path,
    state: &UpdateState,
) -> Result<()> {
    if !request_id(id) || !proof_valid(proof) || !proof_valid(grant) {
        return Err("Invalid download authorization.".into());
    }
    let response=client.get(format!("{}/api/v1/native-updates/{id}/download", verify::origin())).bearer_auth(grant).header("X-Native-Update-Proof",proof)
        .header("Cache-Control","no-store").timeout(Duration::from_secs(300)).send().await.map_err(|_|"Download attempt was interrupted. Request new browser approval; the capability cannot be retried.")?;
    receive(response, a, path, state).await
}
async fn receive(
    mut response: reqwest::Response,
    a: &Artifact,
    path: &Path,
    state: &UpdateState,
) -> Result<()> {
    if response.status() != reqwest::StatusCode::OK {
        return Err("Download was refused or interrupted. Request new browser approval; nothing was installed.".into());
    }
    if response.content_length().is_some_and(|n| n != a.size) {
        return Err("Installer length does not match its signed approval.".into());
    }
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .await
        .map_err(|_| "Could not create protected update staging.")?;
    let mut hasher = Sha256::new();
    let mut count = 0u64;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "Download was interrupted. Request new browser approval.")?
    {
        count = count
            .checked_add(chunk.len() as u64)
            .ok_or("Download exceeded its approved size.")?;
        if count > a.size {
            return Err("Download exceeded its approved size.".into());
        }
        hasher.update(&chunk);
        file.write_all(&chunk)
            .await
            .map_err(|_| "Update disk write failed.")?;
        state.set(
            "downloading",
            "Downloading the exact approved installer.",
            json!({"progress_bytes":count}),
        );
    }
    let hash: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if count != a.size || hash != a.sha256 {
        return Err("Installer SHA-256 or size did not match its signed approval.".into());
    }
    file.sync_all()
        .await
        .map_err(|_| "Verified download could not be saved.")?;
    Ok(())
}

/* ------------------------------------------------------------ automatic check */

/// The settings key (the app's settings.json, beside the Library location).
pub const AUTO_CHECK_KEY: &str = "check_updates_automatically";
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
/// A background check that could not reach the Marketplace tries again later.
const RETRY: Duration = Duration::from_secs(6 * 60 * 60);

/// "Check for updates automatically": on unless the user turned it off (also
/// when the settings file cannot be read: the check is anonymous and changes
/// nothing on its own).
pub fn auto_check_enabled(settings: Option<&Path>) -> bool {
    settings
        .and_then(|file| rw_studio::location::read_settings(file).ok().flatten())
        .and_then(|m| m.get(AUTO_CHECK_KEY).and_then(Value::as_bool))
        .unwrap_or(true)
}
/// Keep the choice in the settings file through the one settings writer
/// (`rw_studio::location::edit_settings`: locked across windows, only this
/// key changed, replaced atomically). A settings file that cannot be read is
/// never rewritten from nothing (it holds the Library location): the choice
/// is refused and the file left as it is (Codex review of d79eaca, P2).
pub fn set_auto_check(settings: &Path, enabled: bool) -> Result<bool> {
    rw_studio::location::edit_settings(settings, |map| {
        map.insert(AUTO_CHECK_KEY.into(), Value::Bool(enabled));
        Ok(())
    })
    .map_err(|e| format!("The update setting could not be saved. {} {}", e.detail, e.fix))?;
    Ok(auto_check_enabled(Some(settings)))
}

/// One anonymous GET of the public catalog, only when nothing else is under
/// way (no approval, download or install is ever disturbed). Discovery only:
/// approval, download and install stay one explicit click each. A failure is
/// silent here; a check by hand shows it. Returns whether it completed.
async fn quiet_check(state: &UpdateState) -> bool {
    if state
        .busy
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return false;
    }
    let done = async {
        let status = state.status();
        if !matches!(status.as_str(), "idle" | "current" | "available" | "unverifiable") {
            return false;
        }
        let mut inner = state.inner.lock().await;
        if inner.authorization.is_some() || inner.downloaded.is_some() {
            return false;
        }
        let Ok(client) = client() else { return false };
        let Ok(catalog) = json_request(&client, CATALOG, None).await else {
            return false;
        };
        let Ok(candidate) = verify::select(&catalog, verify::installed_version()) else {
            return false;
        };
        found(state, &catalog, candidate.as_ref());
        inner.candidate = candidate;
        true
    }
    .await;
    state.busy.store(false, Ordering::SeqCst);
    done
}
/// At launch and once a day while running, when the setting is on.
pub fn background(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        // Let the window open first.
        tokio::time::sleep(Duration::from_secs(15)).await;
        let mut next = std::time::SystemTime::now();
        loop {
            let settings = crate::studio::settings_file(&app);
            if std::time::SystemTime::now() >= next && auto_check_enabled(settings.as_deref()) {
                let state = app.state::<UpdateState>().inner().clone();
                let done = quiet_check(&state).await;
                next = std::time::SystemTime::now() + if done { DAY } else { RETRY };
                if done {
                    let _ = app.emit("update-status", state.snapshot());
                }
            }
            tokio::time::sleep(Duration::from_secs(60 * 60)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::update_testkit as kit;
    #[test]
    fn s256_uses_ascii_verifier_not_decoded_random_bytes() {
        let proof = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert!(proof_valid(proof));
        assert_eq!(
            URL_SAFE_NO_PAD.encode(Sha256::digest(proof.as_bytes())),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        assert_ne!(
            URL_SAFE_NO_PAD.encode(Sha256::digest(URL_SAFE_NO_PAD.decode(proof).unwrap())),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }
    #[test]
    fn proof_and_ids_are_canonical_and_bounded() {
        assert!(request_id("abcdefghijklmnopqrstuvwx"));
        assert!(!request_id("abcdefghijklmnopqrstuvw/"));
        assert!(!proof_valid(&"a".repeat(43)));
        assert!(!proof_valid(&format!(
            "{}=",
            URL_SAFE_NO_PAD.encode([0u8; 32])
        )));
        assert!(proof_valid(&URL_SAFE_NO_PAD.encode([0u8; 32])));
    }
    #[test]
    fn ui_snapshot_contains_no_proof_or_capability() {
        let state = UpdateState::default();
        let snapshot = state.snapshot().to_string();
        for name in [
            "codeVerifier",
            "downloadAuthorization",
            "verifier",
            "grant",
            "envelope",
        ] {
            assert!(!snapshot.contains(name));
        }
        state.set("awaiting_approval","Compare your code.",json!({"verification_code":"ABCD-EF01","verification_uri":"https://deloresai.com/native-updates/abcdefghijklmnopqrstuvwx"}));
        assert_eq!(state.snapshot()["verification_code"], "ABCD-EF01");
    }
    #[test]
    fn authorization_lifetime_is_bounded() {
        assert!(expiry(&json!(Utc::now() - chrono::Duration::seconds(1)), 10).is_err());
        assert!(expiry(&json!(Utc::now() + chrono::Duration::minutes(11)), 10).is_err());
        assert!(expiry(&json!(Utc::now() + chrono::Duration::minutes(9)), 10).is_ok());
        // Outside the window (most often this PC's clock): the words say to check the date and time.
        assert_eq!(expiry(&json!(Utc::now() - chrono::Duration::seconds(1)), 10).unwrap_err(), verify::CLOCK);
        assert_eq!(expiry(&json!(Utc::now() + chrono::Duration::minutes(11)), 10).unwrap_err(), verify::CLOCK);
        assert!(!expiry(&json!("not a time"), 10).unwrap_err().contains("date and time"));
    }
    #[test]
    fn user_agent_names_only_the_product_and_version() {
        assert_eq!(
            user_agent(),
            format!("Reelwright/{} (+https://deloresai.com)", verify::installed_version())
        );
    }
    #[test]
    fn automatic_check_is_on_by_default_and_kept_beside_other_settings() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        assert!(auto_check_enabled(None));
        assert!(auto_check_enabled(Some(&file)));
        std::fs::write(&file, br#"{"library_root":"D:\\Films"}"#).unwrap();
        assert!(auto_check_enabled(Some(&file)));
        assert!(!set_auto_check(&file, false).unwrap());
        assert!(!auto_check_enabled(Some(&file)));
        let kept: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(kept["library_root"], "D:\\Films");
        assert!(set_auto_check(&file, true).unwrap());
        // A settings file that cannot be read is never rewritten from nothing:
        // the Library location it holds is not lost, and the choice is refused.
        let broken = br#"{"library_root":"D:\Films","check_updates_automatically":"#;
        std::fs::write(&file, broken).unwrap();
        assert!(auto_check_enabled(Some(&file)));
        assert!(set_auto_check(&file, false).unwrap_err().contains("could not be read"));
        assert_eq!(std::fs::read(&file).unwrap(), broken);
    }
    #[tokio::test]
    async fn real_http_transfer_checks_status_length_and_digest() {
        use std::{
            io::{Read, Write},
            net::TcpListener,
        };
        for case in 0..4 {
            let body = if case == 2 {
                b"wrong".to_vec()
            } else {
                b"right".to_vec()
            };
            let server = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = server.local_addr().unwrap();
            let writer = std::thread::spawn(move || {
                let (mut connection, _) = server.accept().unwrap();
                connection
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut input = [0u8; 2048];
                let _ = connection.read(&mut input);
                let status = if case == 3 { "302 Found" } else { "200 OK" };
                let header = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                connection.write_all(header.as_bytes()).unwrap();
                let _ = connection.write_all(&body);
            });
            let a = Artifact {
                raw: json!({}),
                id: "fixture".into(),
                version: "9.1.0".into(),
                size: if case == 1 { 6 } else { 5 },
                sha256: verify::digest(b"right"),
            };
            let temp = tempfile::tempdir().unwrap();
            let path = temp.path().join("partial");
            let response = client()
                .unwrap()
                .get(format!("http://{address}/fixture"))
                .send()
                .await
                .unwrap();
            let result = receive(response, &a, &path, &UpdateState::default()).await;
            assert_eq!(result.is_ok(), case == 0, "case {case}");
            if case == 0 {
                assert_eq!(std::fs::read(&path).unwrap(), b"right");
            }
            writer.join().unwrap();
        }
    }

    /// A state as it stands after a verified download: the candidate, the
    /// installer staged in its session folder, and an approval that
    /// expires `left` from now.
    fn downloaded(left: chrono::Duration) -> (UpdateState, PathBuf, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let session = dir.path().join(format!("u-{:0<24}", "staged"));
        std::fs::create_dir(&session).unwrap();
        let target = session.join(update_helper::STAGED_INSTALLER);
        std::fs::write(&target, b"verified installer").unwrap();
        let raw = kit::artifact_json("9.0.0", 18, &"0".repeat(64), Utc::now());
        let state = UpdateState::default();
        {
            let mut inner = state.inner.try_lock().unwrap();
            inner.candidate = Some(verify::artifact(&raw).unwrap());
            inner.downloaded = Some(target.clone());
            inner.authorization = Some(Authorization {
                request_id: "abcdefghijklmnopqrstuvwx".into(),
                verifier: Zeroizing::new(kit::random_proof()),
                expires: Utc::now() + left,
                next_poll: Instant::now(),
                grant: None,
                verified: None,
            });
        }
        state.set("ready", "Installer verified.", json!({"available_version":"9.0.0"}));
        (state, target, dir)
    }

    /// Review of 69dfe16 (P3): the app hands off to its helper only with at
    /// least three minutes left on the browser approval, so the helper,
    /// which checks the approval again after the app has closed, never
    /// refuses then. With less, the approval and the download staged under
    /// it are let go (its session folder too) and Settings asks for a new
    /// approval: status "available", the next step Approve in browser.
    #[tokio::test]
    async fn the_handoff_needs_three_minutes_left_on_the_approval() {
        assert_eq!(HANDOFF_MARGIN_SECONDS, 180);
        // Four minutes left: the handoff may go ahead; nothing changes.
        let (state, target, _dir) = downloaded(chrono::Duration::minutes(4));
        handoff_time(&mut *state.inner.lock().await, Utc::now()).unwrap();
        assert!(state.still_installable().await && target.exists());

        // Two minutes left: refused before anything closes, and a new approval is asked for.
        let (state, target, _dir) = downloaded(chrono::Duration::minutes(2));
        let refused = handoff_time(&mut *state.inner.lock().await, Utc::now()).unwrap_err();
        assert_eq!(refused, REAPPROVE);
        assert!(refused.contains("Approve the update in your browser again") && refused.contains("Nothing was installed"), "{refused}");
        {
            let inner = state.inner.lock().await;
            assert!(inner.authorization.is_none() && inner.downloaded.is_none());
            assert!(inner.candidate.is_some(), "the release stays selected for the new approval");
        }
        assert!(!target.parent().unwrap().exists(), "the staged download is removed");
        state.failed("install", &refused).await;
        let view = state.snapshot();
        assert_eq!((view["status"].as_str(), view["ok"].as_bool()), (Some("available"), Some(false)), "{view}");
        assert_eq!(view["message"], REAPPROVE);
        assert_eq!(view["available_version"], "9.0.0");

        // A session a handoff already used (its plan written) is left as it is.
        let (state, target, _dir) = downloaded(chrono::Duration::seconds(90));
        std::fs::write(target.with_file_name("plan.json"), b"{}").unwrap();
        assert!(handoff_time(&mut *state.inner.lock().await, Utc::now()).is_err());
        assert!(target.exists());

        // Already expired: as before (the approval has to be asked for again from a fresh check).
        let (state, _, _dir) = downloaded(chrono::Duration::seconds(-1));
        assert!(handoff_time(&mut *state.inner.lock().await, Utc::now()).unwrap_err().contains("Approval expired"));

        // A refusal with the approval and download still usable keeps "ready".
        let (state, _, _dir) = downloaded(chrono::Duration::minutes(8));
        state.failed("install", "Finish or stop this work before installing the update.").await;
        assert_eq!(state.snapshot()["status"], "ready");
    }

    fn authorization(state: &UpdateState) -> (String, String) {
        let inner = state.inner.try_lock().unwrap();
        let auth = inner.authorization.as_ref().unwrap();
        (auth.request_id.clone(), auth.verifier.to_string())
    }
    async fn poll_until(state: &UpdateState, status: &str) {
        for _ in 0..4 {
            tokio::time::sleep(Duration::from_millis(5100)).await;
            step(state, "poll").await.unwrap();
            if state.status() == status {
                return;
            }
        }
        panic!("never reached {status}: {}", state.snapshot());
    }

    /// (a) The loopback fake Marketplace, end to end over real HTTP: check
    /// (one anonymous GET) -> authorize (S256, browser address) -> poll
    /// (pending, then approved and verified) -> download (one use, bearer
    /// and proof, exact size and SHA-256) -> revalidate (fresh signed
    /// metadata, watermark) -> handoff to a stub helper (proof on stdin, READY).
    /// Then a second approval whose bytes are tampered: refused, nothing kept,
    /// and the one-use capability is not retried.
    #[tokio::test(flavor = "multi_thread")]
    async fn loopback_marketplace_check_authorize_poll_download_revalidate_handoff() {
        let _serial = kit::serial();
        let env = kit::Env::new();
        let installer = kit::installer_bytes(&kit::stub_exe());
        let market = kit::FakeMarketplace::start(&env, "9.0.0", installer.bytes.clone(), installer.header_offset);
        kit::set_origin(Some(market.origin.clone()));
        let state = UpdateState::default();

        // Check: one GET, no account, cookie or proof; the product's own User-Agent.
        step(&state, "check").await.unwrap();
        let view = state.snapshot();
        assert_eq!(view["status"], "available", "{view}");
        assert_eq!(view["available_version"], "9.0.0");
        let seen = market.seen();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].method, "GET");
        assert_eq!(seen[0].target, CATALOG);
        for header in ["authorization", "cookie", "x-native-update-proof", "origin"] {
            assert!(seen[0].header(header).is_none(), "{header}");
        }
        assert_eq!(seen[0].header("user-agent").unwrap(), user_agent());

        // Authorize: the browser address is the request's own page; the snapshot holds the code only.
        step(&state, "authorize").await.unwrap();
        let view = state.snapshot();
        assert_eq!(view["status"], "awaiting_approval");
        let (id, verifier) = authorization(&state);
        assert_eq!(view["verification_uri"], format!("{}/native-updates/{id}", market.origin));
        assert_eq!(kit::opened_list(), [format!("{}/native-updates/{id}", market.origin)]);
        assert!(!view.to_string().contains(&verifier));
        assert!(market.challenge_matches(&id, &verifier));

        // Poll: at most once per five seconds; pending until the browser approves.
        step(&state, "poll").await.unwrap();
        assert_eq!(market.polls(&id), 0, "a poll inside five seconds is not sent");
        poll_until(&state, "awaiting_approval").await;
        assert_eq!(market.polls(&id), 1);
        market.approve(&id);
        poll_until(&state, "approved").await;
        let view = state.snapshot().to_string();
        assert!(!view.contains(&verifier) && !view.contains(&market.grant(&id).unwrap()));

        // Download: one use, the bearer grant and the proof, exact bytes.
        step(&state, "download").await.unwrap();
        let view = state.snapshot();
        assert_eq!(view["status"], "ready", "{view}");
        assert_eq!(view["progress_bytes"], installer.bytes.len() as u64);
        let target = state.inner.try_lock().unwrap().downloaded.clone().unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), installer.bytes);
        assert!(!target.with_file_name("installer.partial").exists());
        let download = market.seen().into_iter().find(|s| s.target.ends_with("/download")).unwrap();
        assert_eq!(download.method, "GET");
        assert_eq!(download.header("x-native-update-proof").unwrap(), verifier);
        assert_eq!(download.header("authorization").unwrap(), format!("Bearer {}", market.grant(&id).unwrap()));
        assert!(!download.target.contains('?'));
        // The capability is gone from memory: a second download is refused locally.
        assert!(state.inner.try_lock().unwrap().authorization.as_ref().unwrap().grant.is_none());

        // Revalidate with the in-memory proof: fresh signed metadata, a later watermark.
        let candidate = state.inner.try_lock().unwrap().candidate.clone().unwrap();
        let before = market.sequence();
        let verified = revalidate(&client().unwrap(), &id, &verifier, &candidate, &root().unwrap()).await.unwrap();
        assert!(verified.sequence > before, "revalidation issues fresh metadata");
        assert_eq!(verified.header_offset, installer.header_offset);
        assert!(revalidate(&client().unwrap(), &id, &kit::random_proof(), &candidate, &root().unwrap()).await.is_err());

        // Handoff: the staged helper (a stub standing in for Reelwright) gets the proof on stdin and answers READY.
        kit::set_current_exe(Some(env.app_exe.clone()));
        let expires = Utc::now() + chrono::Duration::minutes(9);
        update_helper::start(&target, &verified, &id, &verifier, expires).await.unwrap();
        let helper_log = kit::read_log(&target.with_file_name("update-helper.exe"));
        assert_eq!(helper_log.len(), 1, "{helper_log:?}");
        assert_eq!(helper_log[0].get("stdin"), Some(verifier.as_str()));
        assert!(helper_log[0].get("cmdline").unwrap().contains("--reelwright-update-helper"));
        assert!(!helper_log[0].get("cmdline").unwrap().contains(&verifier), "the proof never travels as an argument");
        let plan = std::fs::read_to_string(target.with_file_name("plan.json")).unwrap();
        assert!(!plan.contains(&verifier) && !plan.contains(&market.grant(&id).unwrap()));

        // Tampered bytes on a fresh approval: refused, nothing staged, no retry.
        market.tamper(true);
        step(&state, "authorize").await.unwrap();
        let (second, _) = authorization(&state);
        market.approve(&second);
        poll_until(&state, "approved").await;
        assert!(step(&state, "download").await.unwrap_err().contains("SHA-256 or size"));
        assert!(state.inner.try_lock().unwrap().authorization.is_none());
        assert!(step(&state, "download").await.is_err());
        assert_eq!(market.downloads(&second), 1, "a failed transfer is never retried");
        kit::clear();
    }

    /// Review of 69dfe16 (P2): when the catalog's only newer Reelwright is one
    /// this copy cannot verify (here a later Marketplace policy), a check by
    /// hand and the automatic check both say so, with the Marketplace page,
    /// instead of "no newer release"; nothing can be approved or installed.
    /// With a release it can verify listed too, that release is offered.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_newer_release_this_copy_cannot_verify_is_named_with_the_marketplace_page() {
        let _serial = kit::serial();
        let env = kit::Env::new();
        let installer = kit::installer_bytes(&kit::stub_exe());
        let market = kit::FakeMarketplace::start(&env, "9.0.0", installer.bytes, installer.header_offset);
        kit::set_origin(Some(market.origin.clone()));
        let mut later = market.artifact();
        later["policyVersion"] = json!("2027-01-01.release.2");
        market.list(Some(vec![later.clone()]));
        let state = UpdateState::default();
        step(&state, "check").await.unwrap();
        let view = state.snapshot();
        assert_eq!(view["status"], "unverifiable", "{view}");
        assert_eq!(view["ok"], true);
        assert_eq!(view["available_version"], Value::Null);
        assert_eq!(view["unverifiable_version"], "9.0.0");
        assert_eq!(view["marketplace_page"], verify::MARKETPLACE_PAGE);
        let words = view["message"].as_str().unwrap();
        assert!(words.contains("cannot verify") && words.contains("https://deloresai.com/apps/reelwright"), "{words}");
        assert!(!words.contains("No newer"), "{words}");
        // Never offered: approval is refused locally, and nothing but the catalog was asked.
        assert!(step(&state, "authorize").await.unwrap_err().contains("Check for an approved update first"));
        assert!(market.seen().iter().all(|s| s.method == "GET" && s.target == CATALOG));
        // The automatic check keeps saying so (and runs from this state).
        let quiet = UpdateState::default();
        assert!(quiet_check(&quiet).await);
        assert_eq!(quiet.snapshot()["status"], "unverifiable");
        assert!(quiet_check(&quiet).await, "it checks again from this state");
        // Listed beside one it can verify: that one is offered, and the notice goes.
        market.list(Some(vec![market.artifact(), later]));
        step(&state, "check").await.unwrap();
        let view = state.snapshot();
        assert_eq!((view["status"].as_str(), view["available_version"].as_str()), (Some("available"), Some("9.0.0")), "{view}");
        assert_eq!(view["unverifiable_version"], Value::Null);
        // Nothing newer at all: the plain words.
        market.list(Some(Vec::new()));
        assert!(quiet_check(&quiet).await);
        assert_eq!(quiet.snapshot()["status"], "current");
        assert_eq!(quiet.snapshot()["unverifiable_version"], Value::Null);
        kit::clear();
    }

    /// The automatic check: silent when the Marketplace is unreachable, and it
    /// never disturbs an approval that is under way.
    #[tokio::test(flavor = "multi_thread")]
    async fn automatic_check_is_silent_offline_and_leaves_an_approval_alone() {
        let _serial = kit::serial();
        let env = kit::Env::new();
        // Nothing listens here: the check fails and the state does not change.
        kit::set_origin(Some(kit::closed_origin()));
        let state = UpdateState::default();
        assert!(!quiet_check(&state).await);
        assert_eq!(state.snapshot()["status"], "idle");
        assert!(!state.busy.load(Ordering::SeqCst));
        let installer = kit::installer_bytes(&kit::stub_exe());
        let market = kit::FakeMarketplace::start(&env, "9.0.0", installer.bytes, installer.header_offset);
        kit::set_origin(Some(market.origin.clone()));
        assert!(quiet_check(&state).await);
        assert_eq!(state.snapshot()["status"], "available");
        step(&state, "authorize").await.unwrap();
        let requests = market.seen().len();
        assert!(!quiet_check(&state).await);
        assert_eq!(state.snapshot()["status"], "awaiting_approval");
        assert_eq!(market.seen().len(), requests, "no request while an approval is under way");
        kit::clear();
    }
}
