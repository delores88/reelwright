//! The Socials view's commands (docs/SOCIAL-SETUP.md §2) over
//! `rw_studio::socials`: each platform's guides and checklist. Accounts,
//! Connect and Disconnect stay the publishing commands in `slice4.rs`, so the
//! Socials view and Publish read one account store.
use crate::slice4::{self, Publishing};
use crate::studio::{blocking, places};
use crate::update_storage::{ADMISSION, work};
use rw_studio::{StudioError, harness, publish, setup_tools, socials, tools};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};
use tauri::{Emitter, Manager};

type StudioResult<T> = Result<T, StudioError>;

pub(crate) fn card(e: anyhow::Error) -> StudioError {
    StudioError::new("socials", "Socials setup", e.to_string(), "Try again.")
}

/// One platform's guides (Do it myself, Why it works this way, the guided
/// checklist), read from the knowledge base now.
#[tauri::command]
pub async fn socials_guide(platform: String) -> StudioResult<socials::Guide> {
    blocking(move || socials::guide(&platform).map_err(card)).await
}

/// The user ticks a checklist step in the view.
#[tauri::command]
pub async fn socials_check(platform: String, step: String, state: String) -> StudioResult<String> {
    blocking(move || socials::set_check(&socials::root().map_err(card)?, &platform, &step, &state, "").map_err(card)).await
}

/* ------------------------------------------------------------ setup chats */

fn root() -> StudioResult<std::path::PathBuf> {
    socials::root().map_err(card)
}

/// The setup chats (Socials view only; Library, Studio and Navigator list film chats).
#[tauri::command]
pub async fn socials_chats() -> StudioResult<Vec<socials::SetupChat>> {
    blocking(move || Ok(socials::list(&root()?))).await
}

/// "Set up <platform>" (a chat briefed from that platform's playbook) or "Ask about setup" (no platform).
#[tauri::command]
pub async fn socials_chat_new(platform: Option<String>, provider: String) -> StudioResult<socials::SetupChat> {
    blocking(move || socials::create(&root()?, platform.as_deref(), &provider).map_err(card)).await
}

#[tauri::command]
pub async fn socials_chat_rename(chat: String, name: String) -> StudioResult<()> {
    blocking(move || socials::rename(&root()?, &chat, &name).map_err(card)).await
}

#[tauri::command]
pub async fn socials_chat_archive(chat: String, archived: bool) -> StudioResult<()> {
    blocking(move || socials::archive(&root()?, &chat, archived).map_err(card)).await
}

/// One setup chat's turns and the message running now (the film chats' record format).
#[tauri::command]
pub async fn socials_chat_state(chat: String) -> StudioResult<harness::State> {
    blocking(move || harness::state(&socials::journal(&root()?, &chat).map_err(card)?).map_err(card)).await
}

/// Send a message in a setup chat: the same native harness as film chats, in the setup workspace.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn socials_chat_send(
    app: tauri::AppHandle,
    chat: String,
    request_id: String,
    provider: String,
    text: String,
    mode: String,
    model: Option<String>,
    effort: Option<String>,
    attachments: Option<Vec<String>>,
) -> StudioResult<harness::Turn> {
    let _permit = ADMISSION.enter(work::DIRECTOR)?;
    let places = places(&app);
    blocking(move || {
        let adapter = tools::find(&places, "agents")?;
        let root = root()?;
        let id = request_id.clone();
        let req = harness::Request {
            request_id,
            chat: String::new(),
            provider,
            text,
            mode,
            model,
            effort,
            behavior: None,
            attachments: attachments.unwrap_or_default().into_iter().map(std::path::PathBuf::from).collect(),
        };
        let (emitter, key) = (app.clone(), chat.clone());
        let host = AppHost(app.clone());
        socials::send(&root, &chat, &adapter, req, &host, move |event: Value| {
            let _ = emitter.emit("setup-harness", json!({"chat": key, "request_id": id, "event": event}));
        })
        .map_err(card)
    })
    .await
}

#[tauri::command]
pub async fn socials_chat_stop(chat: String, request_id: String) -> StudioResult<()> {
    blocking(move || harness::stop(&socials::journal(&root()?, &chat).map_err(card)?, &request_id).map_err(card)).await
}

#[tauri::command]
pub async fn socials_chat_answer(chat: String, request_id: String, approval_id: String, allow: bool) -> StudioResult<()> {
    blocking(move || harness::answer(&socials::journal(&root()?, &chat).map_err(card)?, &request_id, &approval_id, allow).map_err(card)).await
}

/* ------------------------------------------------------------ the setup tools' app side */

enum Answer {
    Done,
    Secret(setup_tools::Sensitive),
}

/// The cards and dialogs a setup chat is waiting on, by id: Done / Cancel on a
/// "Your turn" card, or the value from the masked dialog. Dropping a waiter
/// (Cancel, or the message ended) answers "cancelled".
#[derive(Default)]
pub struct SetupWaits(Mutex<HashMap<String, (String, mpsc::Sender<Answer>)>>);
impl SetupWaits {
    fn wait(&self, id: &str, chat: &str) -> mpsc::Receiver<Answer> {
        let (tx, rx) = mpsc::channel();
        self.0.lock().unwrap().insert(id.to_owned(), (chat.to_owned(), tx));
        rx
    }
    fn answer(&self, id: &str, answer: Option<Answer>) -> bool {
        let Some((_, tx)) = self.0.lock().unwrap().remove(id) else { return false };
        if let Some(a) = answer {
            let _ = tx.send(a);
        }
        true
    }
}

/// The app as rw_studio::setup_tools sees it: events to the Socials view, the
/// publishing desk Publish uses, and the waits above.
pub(crate) struct AppHost(pub(crate) tauri::AppHandle);

fn platform_of(p: &str) -> anyhow::Result<publish::Platform> {
    serde_json::from_value(json!(p)).map_err(|_| anyhow::anyhow!("Choose youtube, linkedin, instagram or tiktok."))
}

impl setup_tools::Host for AppHost {
    fn app_version(&self) -> String {
        // tauri.conf.json's, as the installer and the update check name it (its test checks that).
        crate::update_verify::installed_version().to_owned()
    }
    fn platform_status(&self, platform: &str) -> anyhow::Result<Value> {
        let p = platform_of(platform)?;
        let row = slice4::available().into_iter().find(|c| c.row.platform == p);
        let desk = Arc::clone(&self.0.state::<Publishing>().desk);
        let accounts: Vec<Value> = desk
            .accounts()
            .map_err(|e| anyhow::anyhow!("{}: {}", e.title, e.detail))?
            .into_iter()
            .filter(|a| a.platform == p)
            .map(|a| json!({"account": a.display, "kind": a.kind, "availability": a.availability, "health": a.health, "expires_unix": a.expires_unix}))
            .collect();
        Ok(json!({
            "platform": platform,
            "name": row.as_ref().map(|r| r.row.name),
            "route": row.as_ref().map(|r| r.row.route),
            "direct_posting": row.as_ref().is_some_and(|r| r.row.route == "api"),
            "waiting_on_platform_review": row.as_ref().is_some_and(|r| r.awaiting),
            "note": row.as_ref().map(|r| r.row.note),
            "accounts": accounts,
        }))
    }
    fn checklist_changed(&self, platform: &str) {
        let _ = self.0.emit("setup-checklist", json!({"platform": platform}));
    }
    fn handoff(&self, card: &setup_tools::Handoff) -> anyhow::Result<&'static str> {
        let waits = self.0.state::<SetupWaits>();
        let rx = card.wait.then(|| waits.wait(&card.id, &card.chat));
        self.0.emit("setup-handoff", card)?;
        Ok(match rx {
            None => "shown",
            Some(rx) => match rx.recv() {
                Ok(Answer::Done) => "done",
                _ => "cancelled",
            },
        })
    }
    fn connect(&self, platform: &str) -> anyhow::Result<Value> {
        let p = platform_of(platform)?;
        if let Some(c) = slice4::available().into_iter().find(|c| c.row.platform == p && c.row.route != "api") {
            anyhow::bail!("{} has no direct posting in this copy of Reelwright: {}", c.row.name, c.row.note);
        }
        let publishing = self.0.state::<Publishing>();
        let cancel = Arc::new(AtomicBool::new(false));
        if let Ok(mut c) = publishing.connecting.lock()
            && let Some(old) = c.replace(Arc::clone(&cancel))
        {
            old.store(true, Ordering::Release);
        }
        let _ = self.0.emit("setup-connecting", json!({"platform": platform}));
        let result = publishing.desk.connect(p, publish::open_in_browser, &cancel);
        if let Ok(mut c) = publishing.connecting.lock() {
            *c = None;
        }
        let _ = self.0.emit("setup-accounts", json!({"platform": platform}));
        let a = result.map_err(|e| anyhow::anyhow!("{}: {} {}", e.title, e.detail, e.fix))?;
        Ok(json!({"platform": platform, "account": a.display, "health": a.health, "expires_unix": a.expires_unix}))
    }
    fn prompt_secret(&self, ask: &setup_tools::SecretAsk) -> anyhow::Result<Option<setup_tools::Sensitive>> {
        let rx = self.0.state::<SetupWaits>().wait(&ask.id, &ask.chat);
        self.0.emit("setup-secret", ask)?;
        Ok(match rx.recv() {
            Ok(Answer::Secret(v)) => Some(v),
            _ => None,
        })
    }
    fn stored(&self, item: &setup_tools::Stored) {
        let _ = self.0.emit("setup-stored", item);
    }
    fn cancel(&self, chat: &str) {
        self.0.state::<SetupWaits>().0.lock().unwrap().retain(|_, (c, _)| c != chat);
        let _ = self.0.emit("setup-cancel", json!({"chat": chat}));
    }
    fn preload_redaction(&self) {
        // The publishing desk may be busy with an upload: read the sign-ins beside the message, not before it.
        let app = self.0.clone();
        std::thread::spawn(move || setup_tools::remember_all(app.state::<Publishing>().desk.grant_values()));
    }
}

/// The user pressed Done (true) or Cancel (false) on a "Your turn" card.
#[tauri::command]
pub async fn socials_handoff_answer(waits: tauri::State<'_, SetupWaits>, id: String, done: bool) -> StudioResult<bool> {
    Ok(waits.answer(&id, done.then_some(Answer::Done)))
}

/// The masked dialog's value: straight to the waiting tool, which stores it in
/// Credential Manager. It is never echoed back, logged or shown to the agent.
#[tauri::command]
pub async fn socials_secret_submit(waits: tauri::State<'_, SetupWaits>, id: String, value: String) -> StudioResult<bool> {
    Ok(waits.answer(&id, Some(Answer::Secret(setup_tools::Sensitive::new(value)))))
}

#[tauri::command]
pub async fn socials_secret_cancel(waits: tauri::State<'_, SetupWaits>, id: String) -> StudioResult<bool> {
    Ok(waits.answer(&id, None))
}

/// The items setup chats stored in Credential Manager: names and dates, never values.
#[tauri::command]
pub async fn socials_stored() -> StudioResult<Vec<setup_tools::Stored>> {
    blocking(move || Ok(setup_tools::stored(&root()?))).await
}

/// Delete one stored item from Credential Manager (the user's click).
#[tauri::command]
pub async fn socials_stored_delete(target: String) -> StudioResult<()> {
    blocking(move || setup_tools::delete_stored(&root()?, &setup_tools::Vault, &target).map_err(card)).await
}
