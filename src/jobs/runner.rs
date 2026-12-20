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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::JobId;

    #[tokio::test]
    async fn unknown_job_kind_is_a_permanent_failure() {
        let job = ClaimedJob {
            id: JobId(1),
            kind: "nothing.known".to_owned(),
            payload: serde_json::json!({}),
            attempt: 1,
        };
        assert!(matches!(
            AppJobRunner.run(job).await,
            Err(JobError::Permanent(_))
        ));
    }
}
