//! The app's own record of the jobs it is running, kept on the native side.
//!
//! The interface can be closed, reopened or switched to another screen while
//! a job runs, and it forgets everything when it does. This board does not.
//! A screen that mounts asks the board what is running and what finished
//! while it was away, so the cancel and check-result controls are never lost.
//!
//! Every entry is keyed by **helper and request id together**. An update for
//! one request can never change another request's entry: an older job's late
//! completion cannot overwrite the card of a newer job on the same helper.
//!
//! Every change stamps the entry it touched with the board's next
//! **revision**, a number that only grows. A screen that receives events and
//! snapshots in any order keeps, per request, whichever copy has the higher
//! revision, so a late snapshot can never undo a newer completion, and a
//! finished entry (always stamped after its active one) is never replaced
//! by an older "running".

use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Starting,
    Running,
    /// The job ended on the helper; its files are being copied back.
    Fetching,
}

/// Where a cancel stands. "Requested" is not "stopped": only the helper's
/// receipt confirms a cancel, and until then the job may still be running.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CancelState {
    NotRequested,
    Requested,
    /// The helper's receipt says the job was stopped.
    Confirmed,
    /// A cancel was sent and nothing confirmed it.
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ActiveJob {
    pub helper_id: String,
    pub request_id: String,
    pub started_at: u64,
    pub phase: Phase,
    pub frame: u32,
    pub total: u32,
    pub message: String,
    pub frame_seconds: Vec<f32>,
    pub cancel: CancelState,
    /// The board's revision when this entry last changed.
    pub revision: u64,
}

/// A job that ended, with whatever the app wants the screen to show for it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FinishedJob<T> {
    pub helper_id: String,
    pub request_id: String,
    pub finished_at: u64,
    pub result: T,
    /// The board's revision when this entry last changed.
    pub revision: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct Snapshot<T> {
    pub active: Vec<ActiveJob>,
    pub finished: Vec<FinishedJob<T>>,
    /// The board's revision when the snapshot was taken.
    pub revision: u64,
}

const MAX_FINISHED: usize = 16;

#[derive(Debug)]
pub struct JobBoard<T> {
    active: Vec<ActiveJob>,
    finished: Vec<FinishedJob<T>>,
    revision: u64,
}
impl<T> Default for JobBoard<T> {
    fn default() -> Self {
        Self {
            active: Vec::new(),
            finished: Vec::new(),
            revision: 0,
        }
    }
}

impl<T: Clone> JobBoard<T> {
    fn next_revision(&mut self) -> u64 {
        self.revision += 1;
        self.revision
    }
    /// The active entry, stamped with the next revision because the caller
    /// is about to change it.
    fn find(&mut self, helper_id: &str, request_id: &str) -> Option<&mut ActiveJob> {
        let index = self
            .active
            .iter()
            .position(|job| job.helper_id == helper_id && job.request_id == request_id)?;
        let revision = self.next_revision();
        let job = &mut self.active[index];
        job.revision = revision;
        Some(job)
    }
    /// Whether exactly this helper's request is still running.
    pub fn is_active(&self, helper_id: &str, request_id: &str) -> bool {
        self.active.iter().any(|job| job.helper_id == helper_id && job.request_id == request_id)
    }
    /// Record a job as started. `total` is the number of steps the app
    /// itself expects; nothing a helper says can raise it later.
    pub fn start(&mut self, helper_id: &str, request_id: &str, total: u32, now: u64) {
        if !self.is_active(helper_id, request_id) {
            let revision = self.next_revision();
            self.active.push(ActiveJob {
                helper_id: helper_id.to_owned(),
                request_id: request_id.to_owned(),
                started_at: now,
                phase: Phase::Starting,
                frame: 0,
                total,
                message: String::new(),
                frame_seconds: Vec::new(),
                cancel: CancelState::NotRequested,
                revision,
            });
        }
    }
    /// Apply progress to exactly this helper's request. A frame number is
    /// clamped to the job's own total and never moves backwards. Returns the
    /// updated entry, or None when no such job is active (a stale event).
    pub fn progress(&mut self, helper_id: &str, request_id: &str, frame: Option<u32>, message: Option<&str>, seconds: Option<f32>) -> Option<ActiveJob> {
        let job = self.find(helper_id, request_id)?;
        job.phase = Phase::Running;
        if let Some(frame) = frame {
            let frame = frame.min(job.total);
            if frame > job.frame {
                job.frame = frame;
                if let Some(seconds) = seconds.filter(|s| s.is_finite() && *s >= 0.0) {
                    if job.frame_seconds.len() < job.total as usize {
                        job.frame_seconds.push(seconds);
                    }
                }
            }
        }
        if let Some(message) = message {
            job.message = message.chars().take(200).collect();
        }
        Some(job.clone())
    }
    pub fn phase(&mut self, helper_id: &str, request_id: &str, phase: Phase) -> Option<ActiveJob> {
        let job = self.find(helper_id, request_id)?;
        job.phase = phase;
        Some(job.clone())
    }
    /// Mark a cancel as requested. Returns the job, so the caller knows which
    /// helper it belongs to; None when it is no longer active, which the
    /// caller must report as a refusal, not as a cancel that was sent.
    pub fn cancel_requested(&mut self, request_id: &str) -> Option<ActiveJob> {
        let index = self.active.iter().position(|job| job.request_id == request_id)?;
        let revision = self.next_revision();
        let job = &mut self.active[index];
        job.revision = revision;
        if job.cancel == CancelState::NotRequested {
            job.cancel = CancelState::Requested;
        }
        Some(job.clone())
    }
    /// Whether a cancel was requested for this job while it was active.
    pub fn cancel_was_requested(&self, helper_id: &str, request_id: &str) -> bool {
        self.active
            .iter()
            .any(|job| job.helper_id == helper_id && job.request_id == request_id && job.cancel != CancelState::NotRequested)
    }
    /// Move exactly this helper's request from active to finished. Any other
    /// job, including a newer one on the same helper, is left alone.
    pub fn finish(&mut self, helper_id: &str, request_id: &str, result: T, now: u64) {
        self.active
            .retain(|job| !(job.helper_id == helper_id && job.request_id == request_id));
        self.finished
            .retain(|job| !(job.helper_id == helper_id && job.request_id == request_id));
        let revision = self.next_revision();
        self.finished.push(FinishedJob {
            helper_id: helper_id.to_owned(),
            request_id: request_id.to_owned(),
            finished_at: now,
            result,
            revision,
        });
        if self.finished.len() > MAX_FINISHED {
            let extra = self.finished.len() - MAX_FINISHED;
            self.finished.drain(..extra);
        }
    }
    /// Change exactly this helper's finished request in place, for example to
    /// keep a reconciled outcome natively so it survives the screen leaving.
    /// Returns false when there is no such finished entry.
    pub fn amend_finished(&mut self, helper_id: &str, request_id: &str, change: impl FnOnce(&mut T)) -> bool {
        let Some(index) = self
            .finished
            .iter()
            .position(|job| job.helper_id == helper_id && job.request_id == request_id)
        else {
            return false;
        };
        let revision = self.next_revision();
        let job = &mut self.finished[index];
        change(&mut job.result);
        job.revision = revision;
        true
    }
    /// The screen has shown a finished job's result and no longer needs it.
    pub fn dismiss(&mut self, helper_id: &str, request_id: &str) {
        self.finished
            .retain(|job| !(job.helper_id == helper_id && job.request_id == request_id));
    }
    /// What a screen needs when it mounts.
    pub fn snapshot(&self) -> Snapshot<T> {
        Snapshot {
            active: self.active.clone(),
            finished: self.finished.clone(),
            revision: self.revision,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screen_that_left_and_came_back_finds_its_running_job_and_its_controls() {
        let mut board: JobBoard<&str> = JobBoard::default();
        board.start("renderpc", "render-1", 10, 100);
        board.progress("renderpc", "render-1", Some(3), Some("3.5 s"), Some(3.5));
        // The Machines screen unmounts here and forgets everything. Later:
        let seen = board.snapshot();
        assert_eq!(seen.active.len(), 1);
        let job = &seen.active[0];
        assert_eq!((job.helper_id.as_str(), job.request_id.as_str(), job.frame, job.total, job.phase), ("renderpc", "render-1", 3, 10, Phase::Running));
        // The id is there, so Cancel and Check result still have a target.
        assert_eq!(board.cancel_requested("render-1").unwrap().cancel, CancelState::Requested);
        assert!(board.cancel_was_requested("renderpc", "render-1"));
        // A job that finished while the screen was away is still reported.
        board.finish("renderpc", "render-1", "ten frames", 200);
        let seen = board.snapshot();
        assert!(seen.active.is_empty());
        assert_eq!(seen.finished[0].result, "ten frames");
        board.dismiss("renderpc", "render-1");
        assert!(board.snapshot().finished.is_empty());

        // A job that finishes before the screen has even been told its id
        // (the start call had not returned yet): the result is waiting on
        // the board, by that id, when the screen asks.
        board.start("renderpc", "render-quick", 10, 300);
        board.finish("renderpc", "render-quick", "done before the id arrived", 301);
        let seen = board.snapshot();
        assert!(seen.active.is_empty());
        assert_eq!(seen.finished.iter().find(|job| job.request_id == "render-quick").unwrap().result, "done before the id arrived");
        board.dismiss("renderpc", "render-quick");

        // A job whose outcome is unknown stays on the board through any
        // number of visits, so Check result is never lost. Only an explicit
        // dismissal removes it.
        board.start("renderpc", "render-lost", 10, 400);
        board.finish("renderpc", "render-lost", "result unknown", 401);
        for _visit in 0..3 {
            let seen = board.snapshot();
            assert_eq!(seen.finished.len(), 1);
            assert_eq!((seen.finished[0].request_id.as_str(), seen.finished[0].result), ("render-lost", "result unknown"));
        }
        board.dismiss("renderpc", "render-lost");
        assert!(board.snapshot().finished.is_empty());
    }

    #[test]
    fn an_older_jobs_late_completion_never_touches_a_newer_job_on_the_same_helper() {
        let mut board: JobBoard<&str> = JobBoard::default();
        board.start("renderpc", "render-old", 10, 100);
        board.progress("renderpc", "render-old", Some(9), None, None);
        // The owner starts another attempt before the old one reported back.
        board.start("renderpc", "render-new", 10, 150);
        board.progress("renderpc", "render-new", Some(2), None, None);
        // Now the old job's last progress and its completion arrive.
        board.progress("renderpc", "render-old", Some(10), None, None);
        board.finish("renderpc", "render-old", "old result", 160);
        let seen = board.snapshot();
        assert_eq!(seen.active.len(), 1);
        assert_eq!((seen.active[0].request_id.as_str(), seen.active[0].frame), ("render-new", 2), "the new job is untouched");
        assert_eq!(seen.finished.len(), 1);
        assert_eq!(seen.finished[0].request_id, "render-old");
        // Events for a request the board does not know are dropped, whatever
        // helper they name.
        assert!(board.progress("renderpc", "render-unknown", Some(5), None, None).is_none());
        assert!(board.progress("other-pc", "render-new", Some(5), None, None).is_none());
        assert_eq!(board.snapshot().active[0].frame, 2);
    }

    #[test]
    fn a_helper_cannot_inflate_the_frame_count_or_run_it_backwards() {
        let mut board: JobBoard<()> = JobBoard::default();
        board.start("renderpc", "render-1", 10, 0);
        let job = board.progress("renderpc", "render-1", Some(4_000_000_000), Some(&"x".repeat(5000)), Some(f32::NAN)).unwrap();
        assert_eq!((job.frame, job.total), (10, 10), "clamped to the job's own total");
        assert_eq!(job.message.chars().count(), 200);
        assert!(job.frame_seconds.is_empty(), "a time that is not a number is not kept");
        let job = board.progress("renderpc", "render-1", Some(2), None, Some(1.0)).unwrap();
        assert_eq!(job.frame, 10, "never backwards");
        // Finished results are capped, oldest dropped first.
        for n in 0..40 {
            board.finish("renderpc", &format!("job-{n}"), (), n);
        }
        let seen = board.snapshot();
        assert_eq!(seen.finished.len(), 16);
        assert_eq!(seen.finished[0].request_id, "job-24");
    }

    #[test]
    fn revisions_only_grow_so_a_late_snapshot_cannot_undo_a_newer_outcome() {
        let mut board: JobBoard<String> = JobBoard::default();
        board.start("renderpc", "render-1", 10, 0);
        let early = board.snapshot();
        let running = board.progress("renderpc", "render-1", Some(3), None, None).unwrap();
        assert!(running.revision > early.active[0].revision);
        board.finish("renderpc", "render-1", "result unknown".into(), 1);
        let finished = board.snapshot().finished[0].clone();
        // A screen holding the early snapshot, or a "running" event that
        // arrives late, sees a lower revision than the completion: it keeps
        // the completion.
        assert!(finished.revision > running.revision && finished.revision > early.revision);
        // A reconciled outcome is kept on the board, stamped newer still, so
        // returning to the screen shows it instead of "unknown" again.
        assert!(board.amend_finished("renderpc", "render-1", |result| *result = "finished, 10 files".into()));
        let amended = board.snapshot().finished[0].clone();
        assert_eq!(amended.result, "finished, 10 files");
        assert!(amended.revision > finished.revision);
        assert!(!board.amend_finished("renderpc", "render-2", |_| {}), "no such job");
        assert!(!board.amend_finished("other-pc", "render-1", |_| {}), "matched by helper and request together");
        // A cancel for a job that is no longer active is refused, so a caller
        // can say so instead of claiming it was sent.
        assert!(board.cancel_requested("render-1").is_none());
        assert!(!board.is_active("renderpc", "render-1"));
    }
}
