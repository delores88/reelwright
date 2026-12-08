//! A job in the foreground of one held-open SSH session.
//!
//! This is the connected-job design: the worker runs the job as its own
//! child, streams progress as JSON lines, and the session stays open for the
//! job's whole life. (Detached processes started over SSH on Windows died
//! when their session closed; measured in November 2026.)
//!
//! **What a session's end means** (RTX Bridge's rule, `transport.rs`
//! `SESSION_UNSAFE` at `dbc1e2c`, applied strictly):
//! - Nothing here is ever sent twice.
//! - The job is reported finished only on the worker's own `finished` line,
//!   and only when that receipt is for this request: same request id, same
//!   payload digest, state finished. A well-formed receipt for anything else
//!   is refused.
//! - The job is reported as not run only on positive proof: the worker's own
//!   refusal, or an OpenSSH failure (exit 255) that OpenSSH itself explained
//!   as happening before sign-in (unreachable, refused, not SSH, dropped in
//!   the handshake), with not one byte on stdout and a stderr that was read
//!   to its end without being cut short. Silence is not proof.
//! - **Everything else is "result unknown".** A half-written request, a lost
//!   diagnostic, a silent exit after sign-in, a session cut by a cancel that
//!   was never confirmed: none of these prove the job did not run, so the
//!   request id is kept and the caller reconciles with the helper.
//!
//! **Bounds.** The session is read on its own thread into a bounded queue,
//! after each event has been cleaned for display. When the queue is full a
//! log line is dropped and counted, and progress is coalesced to the newest
//! value, so a chatty job cannot grow memory or starve the cancel check. The
//! worker's last word (`finished` or `error`) always gets through. Total log
//! bytes and events per job are capped as well.
//!
//! **Cancel** has three states, kept apart: requested (the cancel line was
//! queued for the worker), confirmed (the receipt says cancelled), unknown
//! (requested, never confirmed).

use crate::{
    error::{BridgeError, ErrorKind, Result, display_text},
    explain::{explain, result_unknown},
    protocol::{
        Control, InputFile, JobEvent, JobSpec, MAX_RECEIPT_LINE, Receipt, ReceiptState, Reply, Request, codes, receipt_matches, valid_job_id,
        valid_owner,
    },
    remote,
    ssh::{self, DialError, Route, Tools},
    worker,
};
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

/// A stdout line longer than this is not one of the worker's ordinary
/// events and is dropped, unless it is its last word: a `finished` line,
/// whose receipt can list up to 2,000 files, is read up to
/// `protocol::MAX_RECEIPT_LINE` (`bounded_line`).
const MAX_LINE: usize = 256 * 1024;
/// How much of a log line is passed on for display.
const MAX_LOG_CHARS: usize = 500;
/// After a cancel is sent, how long the worker has to say `finished`.
const CANCEL_GRACE: Duration = Duration::from_secs(15);
/// Events waiting to be delivered. Beyond this, logs drop and progress coalesces.
const QUEUE: usize = 256;
/// Per job: log text delivered, and events of any kind.
const MAX_LOG_BYTES: u64 = 4 * 1024 * 1024;
const MAX_EVENTS: u64 = 200_000;
/// How much of the session's stderr is kept to classify how it ended.
const STDERR_KEPT: u64 = 64 * 1024;
/// No real job counts more steps than this; a larger total is not believed.
pub const MAX_TOTAL: u32 = 1_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cancel {
    NotRequested,
    /// The worker's receipt says it stopped the job.
    Confirmed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct JobOutcome {
    pub receipt: Receipt,
    /// The receipt is from an earlier session; nothing ran this time.
    pub replayed: bool,
    pub cancel: Cancel,
    /// Log lines dropped because the job wrote faster than they were read.
    pub dropped_logs: u64,
}

/// One line of the session.
#[derive(Debug, PartialEq)]
enum Line {
    /// Within `MAX_LINE`: any of the worker's events.
    Event(String),
    /// Longer than `MAX_LINE` and within `MAX_RECEIPT_LINE`: believed only
    /// as the worker's `finished` event.
    Long(String),
    /// Longer than `MAX_RECEIPT_LINE`: consumed to its end and dropped.
    Dropped,
}
/// Read one line of at most `MAX_RECEIPT_LINE` bytes. A longer line is
/// consumed to its end and dropped, so one oversized line cannot fill memory
/// or desynchronize the stream.
fn bounded_line(reader: &mut impl BufRead) -> std::io::Result<Option<Line>> {
    let mut line = Vec::new();
    let read = reader.by_ref().take(MAX_RECEIPT_LINE as u64 + 1).read_until(b'\n', &mut line)?;
    if read == 0 {
        return Ok(None);
    }
    if line.last() != Some(&b'\n') && line.len() > MAX_RECEIPT_LINE {
        let mut rest = Vec::new();
        loop {
            rest.clear();
            let more = reader.by_ref().take(MAX_LINE as u64).read_until(b'\n', &mut rest)?;
            if more == 0 || rest.last() == Some(&b'\n') {
                break;
            }
        }
        return Ok(Some(Line::Dropped));
    }
    let text = String::from_utf8_lossy(&line).trim_end().to_owned();
    Ok(Some(if line.len() > MAX_LINE { Line::Long(text) } else { Line::Event(text) }))
}
/// What a line says: one of the worker's events, or None for a line that
/// is not one (a long line is only ever the `finished` event).
fn event_of(line: Line) -> Option<JobEvent> {
    match line {
        Line::Event(text) => serde_json::from_str(&text).ok(),
        Line::Long(text) => serde_json::from_str(&text).ok().filter(|event| matches!(event, JobEvent::Finished { .. })),
        Line::Dropped => None,
    }
}

/// What the app shows of an event: log lines lose control characters and
/// are capped, and a step count beyond belief is clamped, since a job writes
/// whatever it likes.
fn sanitized(event: JobEvent) -> JobEvent {
    match event {
        JobEvent::Log { stream, line } => JobEvent::Log {
            stream: if stream == "stderr" { stream } else { "stdout".into() },
            line: display_text(&line, MAX_LOG_CHARS),
        },
        JobEvent::Progress { mut progress, elapsed_s } => {
            progress.message = progress.message.map(|m| display_text(&m, 200));
            progress.total = progress.total.map(|t| t.min(MAX_TOTAL));
            if let (Some(frame), Some(total)) = (progress.frame, progress.total) {
                progress.frame = Some(frame.min(total));
            }
            progress.fraction = progress.fraction.filter(|f| f.is_finite()).map(|f| f.clamp(0.0, 1.0));
            JobEvent::Progress { progress, elapsed_s }
        }
        other => other,
    }
}

/// The reader's side of the bounded queue: decides, for each event, whether
/// it is delivered, coalesced or dropped. Kept apart from the pipes so the
/// policy can be tested on its own.
struct Intake {
    queue: mpsc::SyncSender<JobEvent>,
    pending_progress: Option<JobEvent>,
    log_bytes: u64,
    events: u64,
    dropped: Arc<AtomicU64>,
}
impl Intake {
    /// Returns false when nobody is listening any more.
    fn take(&mut self, event: JobEvent) -> bool {
        let event = sanitized(event);
        // Progress that had to wait goes first, so order is kept. Past the
        // per-job cap it only waits: the newest value is delivered with the
        // worker's last word, and nothing in between.
        if self.events <= MAX_EVENTS {
            if let Some(waiting) = self.pending_progress.take() {
                if let Err(mpsc::TrySendError::Full(waiting)) = self.queue.try_send(waiting) {
                    self.pending_progress = Some(waiting);
                }
            }
        }
        match event {
            // The worker's last word is always delivered, however full the
            // queue: this blocks until there is room.
            JobEvent::Finished { .. } | JobEvent::Error { .. } | JobEvent::Started { .. } => {
                if let Some(waiting) = self.pending_progress.take() {
                    if self.queue.send(waiting).is_err() {
                        return false;
                    }
                }
                self.queue.send(event).is_ok()
            }
            JobEvent::Progress { .. } => {
                self.events += 1;
                if self.events > MAX_EVENTS {
                    // The cap covers progress as well as logs.
                    self.pending_progress = Some(event);
                    return true;
                }
                match self.pending_progress.take() {
                    // Still waiting: the newer value replaces the older one.
                    Some(_) => self.pending_progress = Some(event),
                    None => match self.queue.try_send(event) {
                        Ok(()) => {}
                        Err(mpsc::TrySendError::Full(event)) => self.pending_progress = Some(event),
                        Err(mpsc::TrySendError::Disconnected(_)) => return false,
                    },
                }
                true
            }
            JobEvent::Log { ref line, .. } => {
                self.events += 1;
                self.log_bytes += line.len() as u64;
                if self.log_bytes > MAX_LOG_BYTES || self.events > MAX_EVENTS {
                    self.dropped.fetch_add(1, Ordering::Relaxed);
                    return true;
                }
                match self.queue.try_send(event) {
                    Ok(()) => true,
                    Err(mpsc::TrySendError::Full(_)) => {
                        self.dropped.fetch_add(1, Ordering::Relaxed);
                        true
                    }
                    Err(mpsc::TrySendError::Disconnected(_)) => false,
                }
            }
            JobEvent::Heartbeat { .. } => !matches!(self.queue.try_send(event), Err(mpsc::TrySendError::Disconnected(_))),
        }
    }
}

/// Whether `receipt` is the result of exactly this request: its id, its
/// payload digest and, when the receipt names one, its owner
/// (`protocol::receipt_matches`).
pub fn receipt_is_for(receipt: &Receipt, request_id: &str, digest: &str, owner: &str) -> bool {
    receipt_matches(receipt, request_id, digest, owner)
}
fn foreign_receipt(name: &str) -> BridgeError {
    BridgeError::new(
        ErrorKind::ResultUnknown,
        format!("{name} answered with a result for a different job"),
        format!("The result that came back doesn't belong to the job Reelwright sent, so it was not accepted and no files were fetched. What happened to this job on {name} is not known. Reelwright did not run it again."),
        format!("Repair the worker on {name}, then choose Check result."),
    )
}
fn unclear_refusal(name: &str) -> BridgeError {
    BridgeError::new(
        ErrorKind::ResultUnknown,
        format!("{name} gave an answer that doesn't show whether the job ran"),
        format!("The worker on {name} answered with a refusal this version of Reelwright doesn't know, or refused after the job had already started, so whether it ran is not known. Reelwright did not run it again."),
        format!("Repair the worker on {name}, then choose Check result."),
    )
}
/// The worker's refusals that it only ever sends before it starts anything
/// for a request (`rw-worker/src/jobs.rs` `run_with`, and the closed gate
/// in `main.rs`). Each one, seen before any sign of a start, proves that this
/// request ran nothing.
const REFUSED_BEFORE_START: &[&str] = &[
    codes::BAD_REQUEST,
    codes::BAD_JOB_ID,
    codes::DIGEST_MISMATCH,
    codes::REQUEST_ID_REUSED,
    codes::INPUT_MISMATCH,
    codes::PROGRAM_MISSING,
    codes::START_FAILED,
    codes::STORAGE,
    codes::CLOSED,
];
/// The card for the worker's refusal `code` of a run. `after_start` is
/// whether anything other than a refusal came from the session first (the
/// job's start, its output, a line that is not the worker's). Only a word
/// in `REFUSED_BEFORE_START`, before any such sign, proves nothing ran.
/// "Already running" and "interrupted" before a start are the worker's own
/// evidence that the job ran, and keep their word. Anything else (an
/// unfamiliar word, or any refusal after a start) leaves the result unknown.
pub fn refusal(name: &str, code: &str, after_start: bool) -> BridgeError {
    if after_start {
        return unclear_refusal(name);
    }
    match code {
        codes::ALREADY_RUNNING | codes::INTERRUPTED => worker::coded(name, code),
        known if REFUSED_BEFORE_START.contains(&known) => worker::coded(name, known).proving_nothing_ran(),
        _ => unclear_refusal(name),
    }
}
pub fn cancel_unconfirmed(name: &str) -> BridgeError {
    BridgeError::new(
        ErrorKind::ResultUnknown,
        format!("{name} didn't confirm the cancel"),
        format!("Reelwright asked {name} to stop the job and closed the connection when no confirmation came. The job may have stopped, may have finished, or may still be running."),
        format!("Test the connection to {name}, then choose Check result."),
    )
}

/// Run `spec` on the helper as request `request_id` from `owner` (this
/// computer's enrollment of the helper), calling `on_event` for what the
/// worker streams. Setting `cancel` asks the worker to stop the job. Blocks
/// until the session ends.
#[allow(clippy::too_many_arguments)]
pub fn run(
    tools: &Tools,
    route: &Route,
    name: &str,
    request_id: &str,
    digest: &str,
    owner: &str,
    spec: &JobSpec,
    inputs: &[InputFile],
    gpu_index: Option<u32>,
    cancel: &AtomicBool,
    on_event: &mut dyn FnMut(&JobEvent),
) -> Result<JobOutcome> {
    if !valid_job_id(request_id) || !valid_owner(owner) {
        return Err(BridgeError::local("A job was given an unusable name.").proving_nothing_ran());
    }
    let request = Request::Run {
        request_id: request_id.to_owned(),
        digest: digest.to_owned(),
        spec: spec.clone(),
        inputs: inputs.to_vec(),
        gpu_index,
        owner: owner.to_owned(),
    };
    let mut line = serde_json::to_vec(&request).map_err(|error| BridgeError::from(error).proving_nothing_ran())?;
    line.push(b'\n');

    let mut command = ssh::ssh_command(tools, route, remote::WORKER_RPC, ssh::CONNECT_TIMEOUT_SECS);
    ssh::quiet(&mut command);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Nothing has left this computer if the program cannot start.
    let mut child = command.spawn().map_err(|_| explain(name, &DialError::NotStarted).proving_nothing_ran())?;
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();

    // Writing happens on its own thread, so a session that will not take the
    // request can never hold up the loop that watches for a cancel.
    let (to_worker, outgoing) = mpsc::channel::<Vec<u8>>();
    thread::spawn(move || {
        while let Ok(bytes) = outgoing.recv() {
            if stdin.write_all(&bytes).and_then(|_| stdin.flush()).is_err() {
                break;
            }
        }
        // Dropping stdin here closes the session's input.
    });
    let _ = to_worker.send(line);

    let dropped = Arc::new(AtomicU64::new(0));
    let (queue, incoming) = mpsc::sync_channel::<JobEvent>(QUEUE);
    let mut intake = Intake {
        queue,
        pending_progress: None,
        log_bytes: 0,
        events: 0,
        dropped: dropped.clone(),
    };
    // Any byte on stdout, understood or not, means the session got as far
    // as running something.
    let stdout_seen = Arc::new(AtomicBool::new(false));
    let saw_stdout = stdout_seen.clone();
    // A line that is not one of the worker's events: something ran, so a
    // refusal after it proves nothing. Recorded before the next event is
    // queued, so the loop below sees it in order.
    let stray_seen = Arc::new(AtomicBool::new(false));
    let saw_stray = stray_seen.clone();
    thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        while let Ok(Some(line)) = bounded_line(&mut reader) {
            saw_stdout.store(true, Ordering::Release);
            let blank = matches!(&line, Line::Event(text) if text.trim().is_empty());
            match event_of(line) {
                Some(event) => {
                    if !intake.take(event) {
                        break;
                    }
                }
                None if !blank => saw_stray.store(true, Ordering::Release),
                None => {}
            }
        }
        // The stream ended with progress still waiting: deliver it.
        if let Some(waiting) = intake.pending_progress.take() {
            let _ = intake.queue.send(waiting);
        }
    });
    // stderr is drained for the whole session so it can never stall the job.
    // Only its first 64 KiB are kept, and only to classify how it ended.
    let (errors, error_output) = mpsc::channel::<(Vec<u8>, bool)>();
    thread::spawn(move || {
        let mut kept = Vec::new();
        let _ = stderr.by_ref().take(STDERR_KEPT).read_to_end(&mut kept);
        // Whether anything followed what was kept: a cut-short diagnostic
        // proves nothing.
        let more = std::io::copy(&mut stderr, &mut std::io::sink()).unwrap_or(1);
        let _ = errors.send((kept, more == 0));
    });

    let mut any_output = false;
    let mut finished: Option<(Receipt, bool)> = None;
    let mut refused: Option<(String, bool)> = None;
    // Anything but a refusal came first: the job may have started.
    let mut started = false;
    let mut cancel_sent: Option<Instant> = None;
    let mut killed = false;
    loop {
        match incoming.recv_timeout(Duration::from_millis(100)) {
            Ok(event) => {
                any_output = true;
                match &event {
                    JobEvent::Finished { receipt, replayed } => {
                        finished = Some((receipt.clone(), *replayed));
                        // Passed on only once it is known to be this job's
                        // result: nobody is told "finished" for a receipt
                        // that is about to be refused.
                        if receipt_is_for(receipt, request_id, digest, owner) && receipt.state == ReceiptState::Finished {
                            on_event(&event);
                        }
                    }
                    JobEvent::Error { code } => {
                        refused = Some((code.clone(), started || stray_seen.load(Ordering::Acquire)));
                        on_event(&event);
                    }
                    _ => {
                        started = true;
                        on_event(&event);
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        if finished.is_some() || refused.is_some() {
            break;
        }
        if cancel.load(Ordering::Acquire) && cancel_sent.is_none() {
            let mut control = serde_json::to_vec(&Control::Cancel).unwrap_or_default();
            control.push(b'\n');
            let _ = to_worker.send(control);
            cancel_sent = Some(Instant::now());
        }
        if cancel_sent.is_some_and(|at| at.elapsed() > CANCEL_GRACE) && !killed {
            // The worker did not confirm. Closing the session is all that is
            // left to do here; whether the job stopped is not known.
            let _ = child.kill();
            killed = true;
        }
    }
    // Closing the writer lets a worker that is still there see the session end.
    drop(to_worker);
    let waited = Instant::now();
    let code = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.code(),
            Ok(None) if waited.elapsed() < Duration::from_secs(5) => thread::sleep(Duration::from_millis(25)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let dropped_logs = dropped.load(Ordering::Relaxed);

    if let Some((receipt, replayed)) = finished {
        // Bound to this request before it is believed.
        if !receipt_is_for(&receipt, request_id, digest, owner) || receipt.state != ReceiptState::Finished {
            return Err(foreign_receipt(name));
        }
        return Ok(JobOutcome {
            cancel: if receipt.cancelled && cancel_sent.is_some() {
                Cancel::Confirmed
            } else {
                Cancel::NotRequested
            },
            receipt,
            replayed,
            dropped_logs,
        });
    }
    if let Some((code, after_start)) = refused {
        // The worker refused. Whether that proves anything depends on the
        // word and on whether the job may already have started (`refusal`).
        return Err(refusal(name, &code, after_start));
    }
    // No last word from the worker. Only affirmative evidence says "nothing
    // ran": OpenSSH's own failure (255); not one byte on stdout; stderr read
    // to its end and not cut short; no sign-in line; and OpenSSH's own words
    // for a failure that comes before sign-in. An exit 255 with nothing said,
    // or with something this code does not recognize, is not such evidence.
    let nothing_on_stdout = !any_output && !stdout_seen.load(Ordering::Acquire);
    if let Ok((stderr, complete)) = error_output.recv_timeout(Duration::from_millis(500)) {
        let message = String::from_utf8_lossy(&stderr).to_lowercase();
        let stdout: &[u8] = &[];
        if complete && nothing_on_stdout && !killed && ssh::before_auth(code, stdout, &message) {
            let failure = ssh::classify(code, stdout, &message);
            let explained_before_sign_in = matches!(
                failure,
                ssh::Failure::Rejected | ssh::Failure::Unreachable | ssh::Failure::Mismatch | ssh::Failure::Dropped(ssh::Phase::Handshake)
            );
            if explained_before_sign_in {
                return Err(explain(
                    name,
                    &DialError::Failed {
                        failure,
                        code,
                        stdout: Vec::new(),
                        own: ssh::openssh_own(&message),
                        authenticated: false,
                    },
                )
                .proving_nothing_ran());
            }
        }
    }
    if cancel_sent.is_some() {
        return Err(cancel_unconfirmed(name));
    }
    Err(result_unknown(name))
}

/// The receipt the worker holds for an earlier request, or None when it has
/// no record of it. Safe to ask any number of times. The receipt is returned
/// as the worker gave it; the caller binds it to its own record.
pub fn reconcile(tools: &Tools, route: &Route, name: &str, request_id: &str) -> Result<Option<Receipt>> {
    if !valid_job_id(request_id) {
        return Err(BridgeError::local("A job was given an unusable name."));
    }
    let request = Request::Result {
        request_id: request_id.to_owned(),
    };
    match worker::ask(tools, route, name, &request)? {
        Reply::Receipt { receipt } => Ok(Some(receipt)),
        Reply::Error { code } if code == crate::protocol::codes::NOT_FOUND => Ok(None),
        Reply::Error { code } => Err(worker::coded(name, &code)),
        _ => Err(worker::coded(name, "")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::Progress;
    use std::io::Cursor;

    #[test]
    fn lines_are_bounded_and_an_oversized_one_is_skipped_whole() {
        let mut text = b"{\"event\":\"heartbeat\",\"elapsed_s\":1.0}\r\n".to_vec();
        text.extend(std::iter::repeat_n(b'x', MAX_RECEIPT_LINE * 2 + 17));
        text.extend(b"\n");
        text.extend(std::iter::repeat_n(b'y', MAX_LINE + 1));
        text.extend(b"\nafter\n");
        text.extend(b"no newline at end");
        let mut reader = BufReader::new(Cursor::new(text));
        assert_eq!(
            bounded_line(&mut reader).unwrap(),
            Some(Line::Event("{\"event\":\"heartbeat\",\"elapsed_s\":1.0}".into()))
        );
        assert_eq!(bounded_line(&mut reader).unwrap(), Some(Line::Dropped), "past the last-word limit: dropped");
        let long = bounded_line(&mut reader).unwrap().unwrap();
        assert_eq!(long, Line::Long("y".repeat(MAX_LINE + 1)), "past the event limit: only ever a last word");
        assert_eq!(event_of(long), None);
        assert_eq!(bounded_line(&mut reader).unwrap(), Some(Line::Event("after".into())));
        assert_eq!(bounded_line(&mut reader).unwrap(), Some(Line::Event("no newline at end".into())));
        assert_eq!(bounded_line(&mut reader).unwrap(), None);
        // A long line that is a log line, progress or a refusal is not
        // believed; a long `finished` line is.
        let log = serde_json::to_string(&JobEvent::Log { stream: "stdout".into(), line: "z".repeat(MAX_LINE) }).unwrap();
        assert_eq!(event_of(Line::Long(log.clone())), None);
        assert!(event_of(Line::Event(log)).is_some());
        let mut big = receipt("job-1", "digest-1");
        big.outputs = (0..2000).map(|n| crate::protocol::OutputFile { name: format!("{n:0>48}.png"), size: 99_999, sha256: "ab".repeat(32) }).collect();
        let finished = JobEvent::Finished { receipt: big, replayed: false };
        let line = serde_json::to_string(&finished).unwrap();
        assert!(line.len() > MAX_LINE);
        assert_eq!(event_of(Line::Long(line)), Some(finished));
    }

    fn log(n: usize) -> JobEvent {
        JobEvent::Log {
            stream: "stdout".into(),
            line: format!("line {n}"),
        }
    }
    fn progress(frame: u32) -> JobEvent {
        JobEvent::Progress {
            progress: Progress {
                frame: Some(frame),
                total: Some(10),
                ..Progress::default()
            },
            elapsed_s: frame as f64,
        }
    }
    fn receipt(request_id: &str, digest: &str) -> Receipt {
        Receipt {
            request_id: request_id.into(),
            digest: digest.into(),
            state: ReceiptState::Finished,
            started_at: 1,
            exit_code: Some(0),
            cancelled: false,
            timed_out: false,
            elapsed_s: 1.0,
            outputs: Vec::new(),
            gpu_index: None,
            gpu_process_seen: None,
            inventory: crate::protocol::Inventory::Complete,
            outputs_skipped: 0,
            owner: "owner-1".into(),
        }
    }

    #[test]
    fn a_flood_of_output_stays_bounded_and_the_last_word_still_arrives() {
        let dropped = Arc::new(AtomicU64::new(0));
        let (queue, incoming) = mpsc::sync_channel::<JobEvent>(QUEUE);
        let mut intake = Intake {
            queue,
            pending_progress: None,
            log_bytes: 0,
            events: 0,
            dropped: dropped.clone(),
        };
        // Nobody reads while the job writes 50,000 log lines and 5,000
        // progress updates: the queue holds its bound and nothing blocks.
        for n in 0..50_000 {
            assert!(intake.take(log(n)));
            if n % 10 == 0 {
                assert!(intake.take(progress((n / 10) as u32 % 11)));
            }
        }
        assert!(intake.take(progress(7)));
        let waiting: Vec<JobEvent> = incoming.try_iter().collect();
        assert_eq!(waiting.len(), QUEUE, "the backlog is exactly the queue's bound");
        assert!(dropped.load(Ordering::Relaxed) >= 50_000 - QUEUE as u64);
        // The newest progress was kept, not the oldest: it is delivered ahead
        // of the worker's last word, which always gets through.
        let done = JobEvent::Finished {
            receipt: receipt("job-1", "d1"),
            replayed: false,
        };
        let sender = thread::spawn(move || {
            assert!(intake.take(done));
            intake
        });
        let first = incoming.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(first, progress(7), "progress was coalesced to the newest value");
        assert!(matches!(incoming.recv_timeout(Duration::from_secs(5)).unwrap(), JobEvent::Finished { .. }));
        sender.join().unwrap();
    }

    #[test]
    fn progress_alone_cannot_emit_without_end() {
        let dropped = Arc::new(AtomicU64::new(0));
        let (queue, incoming) = mpsc::sync_channel::<JobEvent>(QUEUE);
        let mut intake = Intake {
            queue,
            pending_progress: None,
            log_bytes: 0,
            events: 0,
            dropped,
        };
        // A job that reports progress a million times, read promptly.
        let mut delivered = 0u64;
        for n in 0..1_000_000u32 {
            assert!(intake.take(progress(n % 11)));
            delivered += incoming.try_iter().count() as u64;
        }
        assert!(delivered <= MAX_EVENTS, "{delivered} progress events delivered");
        // The newest value is still delivered with the worker's last word.
        assert!(intake.take(progress(9)));
        let done = JobEvent::Finished {
            receipt: receipt("job-1", "d1"),
            replayed: false,
        };
        let sender = thread::spawn(move || assert!(intake.take(done)));
        assert_eq!(incoming.recv_timeout(Duration::from_secs(5)).unwrap(), progress(9));
        assert!(matches!(incoming.recv_timeout(Duration::from_secs(5)).unwrap(), JobEvent::Finished { .. }));
        sender.join().unwrap();
    }

    #[test]
    fn log_text_per_job_is_capped_even_when_it_is_read_promptly() {
        let dropped = Arc::new(AtomicU64::new(0));
        let (queue, incoming) = mpsc::sync_channel::<JobEvent>(QUEUE);
        let mut intake = Intake {
            queue,
            pending_progress: None,
            log_bytes: 0,
            events: 0,
            dropped: dropped.clone(),
        };
        let big = "y".repeat(MAX_LOG_CHARS);
        let mut delivered = 0u64;
        for _ in 0..20_000 {
            intake.take(JobEvent::Log {
                stream: "stdout".into(),
                line: big.clone(),
            });
            delivered += incoming.try_iter().count() as u64;
        }
        assert!(delivered * MAX_LOG_CHARS as u64 <= MAX_LOG_BYTES, "{delivered} lines delivered");
        assert_eq!(delivered + dropped.load(Ordering::Relaxed), 20_000);
    }

    #[test]
    fn what_a_job_prints_is_cleaned_and_its_step_count_is_not_believed_blindly() {
        let shown = sanitized(JobEvent::Log {
            stream: "evil\u{1b}[2J".into(),
            line: format!("Fra:3 \u{1b}[31mred\u{7}\r{}", "y".repeat(2000)),
        });
        match shown {
            JobEvent::Log { stream, line } => {
                assert_eq!(stream, "stdout");
                assert!(line.starts_with("Fra:3 [31mred"));
                assert_eq!(line.chars().count(), MAX_LOG_CHARS);
                assert!(!line.chars().any(char::is_control));
            }
            other => panic!("{other:?}"),
        }
        let shown = sanitized(JobEvent::Progress {
            progress: Progress {
                frame: Some(u32::MAX),
                total: Some(u32::MAX),
                fraction: Some(f64::INFINITY),
                message: Some("m\u{0}".repeat(500)),
            },
            elapsed_s: 1.0,
        });
        match shown {
            JobEvent::Progress { progress, .. } => {
                assert_eq!((progress.frame, progress.total), (Some(MAX_TOTAL), Some(MAX_TOTAL)));
                assert_eq!(progress.fraction, None);
                assert_eq!(progress.message.unwrap().chars().count(), 200);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_well_formed_receipt_for_another_request_is_not_this_jobs_result() {
        let mine = receipt("job-1", "digest-1");
        assert!(receipt_is_for(&mine, "job-1", "digest-1", "owner-1"));
        // Right id, other payload; right payload, other id; another owner.
        assert!(!receipt_is_for(&receipt("job-1", "digest-2"), "job-1", "digest-1", "owner-1"));
        assert!(!receipt_is_for(&receipt("job-2", "digest-1"), "job-1", "digest-1", "owner-1"));
        assert!(!receipt_is_for(&mine, "job-1", "digest-1", "owner-2"));
        let card = foreign_receipt("RenderPC");
        assert_eq!(card.kind, ErrorKind::ResultUnknown);
        assert!(card.detail.contains("not accepted") && card.detail.contains("did not run it again"));
        let card = cancel_unconfirmed("RenderPC");
        assert_eq!(card.kind, ErrorKind::ResultUnknown);
        assert!(card.detail.contains("may still be running"));
    }

    #[test]
    fn a_job_that_cannot_be_sent_is_not_reported_as_unknown_and_never_dials_twice() {
        let tools = Tools {
            ssh: "ssh-that-does-not-exist".into(),
            scp: "scp".into(),
        };
        let route = Route {
            profile: "C:/nowhere/ssh.conf".into(),
            known_hosts: "C:/nowhere/known_hosts".into(),
            alias: "reelwright-x".into(),
        };
        let spec = JobSpec {
            program: "C:\\x.exe".into(),
            args: vec![],
            cwd: None,
            env: Default::default(),
            timeout_s: None,
        };
        let cancel = AtomicBool::new(false);
        let error = run(&tools, &route, "Box", "../x", "d", "owner-1", &spec, &[], None, &cancel, &mut |_| {}).unwrap_err();
        assert!(error.detail.contains("unusable name"));
        let error = run(&tools, &route, "Box", "job-1", "d", "an owner", &spec, &[], None, &cancel, &mut |_| {}).unwrap_err();
        assert!(error.detail.contains("unusable name"));
        // The program could not start, so nothing left this computer: that
        // is known, and it is said plainly.
        let error = run(&tools, &route, "Box", "job-1", "d", "owner-1", &spec, &[], None, &cancel, &mut |_| {}).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Local);
        assert!(reconcile(&tools, &route, "Box", "a b").is_err());
    }

    /// A stand-in for the ssh program: a script that plays one session.
    #[cfg(windows)]
    fn fake_ssh(dir: &std::path::Path, script: &str) -> Tools {
        let path = dir.join("fake-ssh.cmd");
        std::fs::write(&path, script).unwrap();
        Tools {
            ssh: path,
            scp: "scp".into(),
        }
    }

    #[cfg(windows)]
    #[test]
    fn every_ambiguous_ending_is_result_unknown_and_only_proof_says_nothing_ran() {
        let dir = tempfile::tempdir().unwrap();
        let route = Route {
            profile: dir.path().join("ssh.conf"),
            known_hosts: dir.path().join("known_hosts"),
            alias: "reelwright-x".into(),
        };
        let spec = JobSpec {
            program: "C:\\x.exe".into(),
            args: vec![],
            cwd: None,
            env: Default::default(),
            timeout_s: None,
        };
        let cancel = AtomicBool::new(false);
        let told_finished = std::cell::Cell::new(false);
        let go = |script: &str| {
            told_finished.set(false);
            let tools = fake_ssh(dir.path(), script);
            run(&tools, &route, "Box", "job-1", "digest-1", "owner-1", &spec, &[], None, &cancel, &mut |event| {
                if matches!(event, JobEvent::Finished { .. }) {
                    told_finished.set(true);
                }
            })
        };
        let auth = "echo Authenticated to 192.168.1.9 ([192.168.1.9]:22) using \"publickey\". 1>&2\r\n";
        // Signed in, then silence and a non-255 exit. Not "worker missing",
        // not "failed": the job may have run.
        let error = go(&format!("@echo off\r\n{auth}exit /b 1\r\n")).unwrap_err();
        assert_eq!(error.kind, ErrorKind::ResultUnknown, "silent exit after sign-in");
        // Signed in, the worker started the job, then the link broke.
        let error = go(&format!("@echo off\r\n{auth}echo {{\"event\":\"started\",\"request_id\":\"job-1\",\"pid\":1,\"worker\":\"0.0.1\"}}\r\necho client_loop: send disconnect: Connection reset 1>&2\r\nexit /b 255\r\n")).unwrap_err();
        assert_eq!(error.kind, ErrorKind::ResultUnknown, "drop after the job started");
        // A silent exit with no diagnostics at all proves nothing either,
        // and that includes OpenSSH's own exit code with nothing said.
        let error = go("@echo off\r\nexit /b 3\r\n").unwrap_err();
        assert_eq!(error.kind, ErrorKind::ResultUnknown, "no evidence either way");
        let error = go("@echo off\r\nexit /b 255\r\n").unwrap_err();
        assert_eq!(error.kind, ErrorKind::ResultUnknown, "exit 255 with no diagnostic");
        let error = go("@echo off\r\necho something this code does not recognize 1>&2\r\nexit /b 255\r\n").unwrap_err();
        assert_eq!(error.kind, ErrorKind::ResultUnknown, "exit 255 with an unrecognized diagnostic");
        // A line on stdout that is not one of the worker's still shows the
        // session ran something, whatever stderr then claims.
        let error = go("@echo off\r\necho not json at all\r\necho ssh: connect to host 192.168.1.9 port 22: Connection refused 1>&2\r\nexit /b 255\r\n").unwrap_err();
        assert_eq!(error.kind, ErrorKind::ResultUnknown, "unclassified stdout");
        // A diagnostic longer than what is kept was cut short: no proof.
        let long = format!("@echo off\r\nfor /L %%i in (1,1,1500) do echo {} 1>&2\r\necho ssh: connect to host 192.168.1.9 port 22: Connection refused 1>&2\r\nexit /b 255\r\n", "x".repeat(60));
        let error = go(&long).unwrap_err();
        assert_eq!(error.kind, ErrorKind::ResultUnknown, "truncated diagnostics");
        // Proof that nothing ran: OpenSSH's own failure before sign-in.
        let error = go("@echo off\r\necho ssh: connect to host 192.168.1.9 port 22: Connection refused 1>&2\r\nexit /b 255\r\n").unwrap_err();
        assert_eq!(error.kind, ErrorKind::Unreachable);
        let error = go("@echo off\r\necho ada@192.168.1.9: Permission denied (publickey). 1>&2\r\nexit /b 255\r\n").unwrap_err();
        assert_eq!(error.kind, ErrorKind::LoginRefused);
        // The worker's own refusal is a known answer too, and before any
        // start it proves nothing ran.
        let error = go(&format!("@echo off\r\n{auth}echo {{\"event\":\"error\",\"code\":\"request_id_reused\"}}\r\nexit /b 3\r\n")).unwrap_err();
        assert_eq!(error.kind, ErrorKind::JobFailed);
        assert!(error.nothing_ran());
        let error = go(&format!("@echo off\r\n{auth}echo {{\"event\":\"error\",\"code\":\"worker_closed\"}}\r\nexit /b 3\r\n")).unwrap_err();
        assert!(error.nothing_ran(), "a closed gate ran nothing");
        // OpenSSH's own failure before sign-in proves it too.
        let error = go("@echo off\r\necho ssh: connect to host 192.168.1.9 port 22: Connection refused 1>&2\r\nexit /b 255\r\n").unwrap_err();
        assert!(error.nothing_ran());
        // A refusal proves nothing when the job may have started first, or
        // when it is a word this version doesn't know.
        let started = "echo {\"event\":\"started\",\"request_id\":\"job-1\",\"pid\":1,\"worker\":\"0.0.1\"}\r\n";
        for (what, script) in [
            ("an unfamiliar word after the start", format!("@echo off\r\n{auth}{started}echo {{\"event\":\"error\",\"code\":\"no_such_word\"}}\r\nexit /b 3\r\n")),
            ("a familiar pre-start word after the start", format!("@echo off\r\n{auth}{started}echo {{\"event\":\"error\",\"code\":\"program_missing\"}}\r\nexit /b 3\r\n")),
            ("an unfamiliar word before any start", format!("@echo off\r\n{auth}echo {{\"event\":\"error\",\"code\":\"no_such_word\"}}\r\nexit /b 3\r\n")),
            ("a refusal after a line that is not the worker's", format!("@echo off\r\n{auth}echo something ran here\r\necho {{\"event\":\"error\",\"code\":\"program_missing\"}}\r\nexit /b 3\r\n")),
            ("a refusal after the job's output", format!("@echo off\r\n{auth}echo {{\"event\":\"log\",\"stream\":\"stdout\",\"line\":\"x\"}}\r\necho {{\"event\":\"error\",\"code\":\"storage\"}}\r\nexit /b 3\r\n")),
        ] {
            let error = go(&script).unwrap_err();
            assert_eq!(error.kind, ErrorKind::ResultUnknown, "{what}");
            assert!(!error.nothing_ran() && error.worker_code().is_none(), "{what}");
            assert!(error.detail.contains("did not run it again"), "{what}");
        }
        // A finished receipt for this request is the one way to succeed...
        let mine = serde_json::to_string(&JobEvent::Finished { receipt: receipt("job-1", "digest-1"), replayed: false }).unwrap();
        let outcome = go(&format!("@echo off\r\n{auth}echo {mine}\r\n")).unwrap();
        assert_eq!((outcome.receipt.request_id.as_str(), outcome.cancel), ("job-1", Cancel::NotRequested));
        assert!(told_finished.get());
        // ...and a well-formed receipt for another request, or another
        // payload, is refused and reported as unknown.
        for (id, digest) in [("job-2", "digest-1"), ("job-1", "digest-2")] {
            let other = serde_json::to_string(&JobEvent::Finished { receipt: receipt(id, digest), replayed: false }).unwrap();
            let error = go(&format!("@echo off\r\n{auth}echo {other}\r\n")).unwrap_err();
            assert_eq!(error.kind, ErrorKind::ResultUnknown, "{id} {digest}");
            assert!(error.title.contains("different job"));
            assert!(!told_finished.get(), "the caller is never told an unaccepted result finished");
        }
        // A receipt another computer's request left under this id is not
        // this job's result either.
        let mut theirs = receipt("job-1", "digest-1");
        theirs.owner = "owner-2".into();
        let theirs = serde_json::to_string(&JobEvent::Finished { receipt: theirs, replayed: true }).unwrap();
        let error = go(&format!("@echo off\r\n{auth}echo {theirs}\r\n")).unwrap_err();
        assert_eq!(error.kind, ErrorKind::ResultUnknown);
        assert!(!told_finished.get());
    }

    #[cfg(windows)]
    #[test]
    fn a_finished_receipt_longer_than_any_event_line_still_arrives_whole() {
        let dir = tempfile::tempdir().unwrap();
        let route = Route {
            profile: dir.path().join("ssh.conf"),
            known_hosts: dir.path().join("known_hosts"),
            alias: "reelwright-x".into(),
        };
        let spec = JobSpec {
            program: "C:\\x.exe".into(),
            args: vec![],
            cwd: None,
            env: Default::default(),
            timeout_s: None,
        };
        let cancel = AtomicBool::new(false);
        let auth = "echo Authenticated to 192.168.1.9 ([192.168.1.9]:22) using \"publickey\". 1>&2\r\n";
        // The fifth review's case: 2,000 outputs with 48-character names and
        // five-digit sizes, sent as one line, as the worker sends it.
        let mut big = receipt("job-1", "digest-1");
        big.outputs = (0..2000u64)
            .map(|n| crate::protocol::OutputFile {
                name: format!("{n:0>44}.png"),
                size: 10_000 + n,
                sha256: "ab".repeat(32),
            })
            .collect();
        let send = |event: &JobEvent| {
            let line = serde_json::to_vec(event).unwrap();
            std::fs::write(dir.path().join("line.json"), [&line[..], b"\r\n"].concat()).unwrap();
            let tools = fake_ssh(dir.path(), &format!("@echo off\r\n{auth}echo {{\"event\":\"started\",\"request_id\":\"job-1\",\"pid\":1,\"worker\":\"0.0.1\"}}\r\ntype \"{}\"\r\n", dir.path().join("line.json").display()));
            (line.len(), run(&tools, &route, "Box", "job-1", "digest-1", "owner-1", &spec, &[], None, &cancel, &mut |_| {}))
        };
        let (length, outcome) = send(&JobEvent::Finished { receipt: big.clone(), replayed: false });
        assert!(length > 256 * 1024, "{length}");
        let outcome = outcome.expect("the whole receipt is read");
        assert_eq!(outcome.receipt, big, "every one of the 2,000 files is listed");
        // A log line that long is still not passed on, and the job's end is
        // then unknown, as before.
        let (_, outcome) = send(&JobEvent::Log { stream: "stdout".into(), line: "z".repeat(300 * 1024) });
        assert_eq!(outcome.unwrap_err().kind, ErrorKind::ResultUnknown);
    }
}
