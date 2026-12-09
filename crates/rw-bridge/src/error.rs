//! Plain-language errors. Every error names what happened, why it matters and
//! one recommended fix (docs/UX.md, "every error offers one recommended fix").
//!
//! Every word in an error is a fixed message chosen from the classified
//! cause, plus the helper's own display name. SSH stderr, job output, job
//! payloads and operating-system error text never enter an error: a device
//! on the SSH port, or a job, controls some of that text. The only run-time
//! detail is `exit_code`, a number.

use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    /// A name, address, user or path the app was given is not usable.
    InvalidInput,
    /// The helper's identity has not been confirmed yet.
    NotTrusted,
    /// The computer that answered is not the one that was confirmed.
    HostKeyChanged,
    /// The helper refused this user and key.
    LoginRefused,
    /// This computer's key file could not be used.
    KeyFile,
    /// Nothing answered at the address.
    Unreachable,
    /// Something answered that is not a compatible OpenSSH server.
    NotSsh,
    /// The connection broke off before sign-in; nothing ran.
    Dropped,
    /// The connection ended after sign-in, so what happened on the helper is
    /// not known. Nothing is re-run; the result is reconciled instead.
    ResultUnknown,
    /// The helper did not answer in time.
    Timeout,
    /// The helper is not a Windows PC with the Command Prompt as its SSH shell.
    UnsupportedHelper,
    /// No usable NVIDIA GPU.
    NoGpu,
    /// The worker is not installed on the helper.
    WorkerMissing,
    /// The worker is installed but did not behave.
    WorkerFailed,
    /// A file could not be copied.
    Transfer,
    /// The helper's GPU has no room for this job right now.
    GpuBusy,
    /// The job was cancelled.
    Cancelled,
    /// The job itself failed.
    JobFailed,
    /// The job ran, but on the processor instead of the graphics card.
    GpuNotUsed,
    /// Something on this computer went wrong (files, missing OpenSSH).
    Local,
}

/// An error as the interface shows it: a card with a title, what happened and
/// one fix.
#[derive(Clone, Debug, Serialize)]
pub struct BridgeError {
    pub kind: ErrorKind,
    pub title: String,
    pub detail: String,
    pub fix: String,
    /// The exit code of the program that failed, when there was one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    /// The worker's fixed refusal word, when this card is one. Never shown;
    /// it tells evidence that a job ran ("already running", "interrupted")
    /// from a refusal that proves it did not.
    #[serde(skip)]
    worker_code: Option<&'static str>,
    /// This card is positive proof that the job it is about did not run:
    /// nothing left this computer, sign-in never happened, or the worker
    /// refused it, before starting anything, with a word it only ever sends
    /// then. Never shown. Only such a card may free a job's id.
    #[serde(skip)]
    nothing_ran: bool,
    /// An install got as far as putting its program in place on the helper
    /// and then wasn't confirmed: a worker nobody recorded may be there.
    /// Never shown; the bridge records it on the helper's profile
    /// (`HelperProfile::worker_unconfirmed`), so a full Remove still takes
    /// that worker off.
    #[serde(skip)]
    install_unconfirmed: bool,
}

pub type Result<T> = std::result::Result<T, BridgeError>;

impl BridgeError {
    pub fn new(
        kind: ErrorKind,
        title: impl Into<String>,
        detail: impl Into<String>,
        fix: impl Into<String>,
    ) -> Self {
        Self {
            kind,
            title: title.into(),
            detail: detail.into(),
            fix: fix.into(),
            exit_code: None,
            worker_code: None,
            nothing_ran: false,
            install_unconfirmed: false,
        }
    }
    /// Mark this card as the end of an install that may have left its
    /// program in place unconfirmed (see `install_unconfirmed`).
    pub fn leaving_install_unconfirmed(mut self) -> Self {
        self.install_unconfirmed = true;
        self
    }
    pub fn install_unconfirmed(&self) -> bool {
        self.install_unconfirmed
    }
    /// Mark this card as proof that the job did not run (see `nothing_ran`).
    pub fn proving_nothing_ran(mut self) -> Self {
        self.nothing_ran = true;
        self
    }
    pub fn nothing_ran(&self) -> bool {
        self.nothing_ran
    }
    /// Remember which of the worker's fixed words this card stands for.
    /// Only words in `protocol::codes` are kept.
    pub fn with_worker_code(mut self, code: &str) -> Self {
        self.worker_code = crate::protocol::codes::ALL.iter().copied().find(|known| *known == code);
        self
    }
    pub fn worker_code(&self) -> Option<&'static str> {
        self.worker_code
    }
    pub fn with_exit_code(mut self, code: Option<i32>) -> Self {
        self.exit_code = code;
        self
    }
    pub fn invalid(detail: impl Into<String>, fix: impl Into<String>) -> Self {
        Self::new(ErrorKind::InvalidInput, "That doesn't look right", detail, fix)
    }
    pub fn local(detail: impl Into<String>) -> Self {
        Self::new(
            ErrorKind::Local,
            "Something went wrong on this computer",
            detail,
            "Try again. If it keeps happening, restart Reelwright.",
        )
    }
}

impl std::fmt::Display for BridgeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {} {}", self.title, self.detail, self.fix)
    }
}
impl std::error::Error for BridgeError {}

// The operating system's and the parser's own words are dropped on purpose:
// they can carry paths and fragments of file contents.
impl From<std::io::Error> for BridgeError {
    fn from(_: std::io::Error) -> Self {
        Self::local("A file or program on this computer could not be used.")
    }
}
impl From<serde_json::Error> for BridgeError {
    fn from(_: serde_json::Error) -> Self {
        Self::local("Saved helper settings could not be read.")
    }
}

/// Text that came from outside (a job's output line, a computer's own name)
/// made safe to show: control characters removed, length capped.
pub fn display_text(text: &str, max_chars: usize) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .take(max_chars)
        .collect::<String>()
        .trim()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_carry_fixed_words_and_no_outside_text() {
        let io = std::io::Error::other("C:\\Users\\Ada\\.ssh\\id_ed25519: secret detail");
        let error: BridgeError = io.into();
        let shown = serde_json::to_string(&error).unwrap();
        assert!(!shown.contains("secret") && !shown.contains("id_ed25519"), "{shown}");
        let parse = serde_json::from_str::<u32>("\"hunter2\"").unwrap_err();
        let error: BridgeError = parse.into();
        assert!(!serde_json::to_string(&error).unwrap().contains("hunter2"));
        let coded = BridgeError::local("x").with_exit_code(Some(255));
        assert!(serde_json::to_string(&coded).unwrap().contains("\"exit_code\":255"));
    }

    #[test]
    fn outside_text_loses_control_characters_and_is_capped() {
        assert_eq!(display_text("Render\u{1b}[31mPC\r\n\0", 64), "Render[31mPC");
        assert_eq!(display_text("  spaced  ", 64), "spaced");
        assert_eq!(display_text(&"x".repeat(100), 8), "xxxxxxxx");
    }
}
