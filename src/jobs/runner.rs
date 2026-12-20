//! The application's job runner: maps each job kind to its handler.

use crate::jobs::{ClaimedJob, JobError, JobRunner};

/// Runs the application's jobs. No job kind exists yet: the first one
/// (sending an email) arrives with ticket 0010, which replaces this string
/// dispatch with an exhaustive `match` on a `Job` enum.
#[derive(Debug, Clone, Copy, Default)]
pub struct AppJobRunner;

impl JobRunner for AppJobRunner {
    async fn run(&self, job: ClaimedJob) -> Result<(), JobError> {
        Err(JobError::Permanent(format!(
            "unknown job kind {:?}",
            job.kind
        )))
    }
}
