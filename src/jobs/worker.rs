//! Workers: claim a job, run it, record the outcome.

use std::sync::Arc;
use std::time::Duration;

use sqlx::PgPool;
use tokio_util::sync::CancellationToken;

use crate::jobs::{ClaimedJob, JobError, JobId, JobRunner};

/// First retry delay; it doubles at each attempt.
const FIRST_RETRY_DELAY_SECONDS: i32 = 30;
/// Longest delay between two attempts.
const MAX_RETRY_DELAY_SECONDS: i32 = 3600;
/// `last_error` is a short message; longer ones are cut.
const MAX_ERROR_LENGTH: usize = 1000;

/// How a worker paces itself.
#[derive(Debug, Clone, Copy)]
pub struct WorkerSettings {
    /// Pause after finding the queue empty.
    pub poll_interval: Duration,
    /// Longest time a job may run before counting as a failure.
    pub job_timeout: Duration,
}

impl Default for WorkerSettings {
    fn default() -> Self {
        Self {
            poll_interval: Duration::from_secs(1),
            job_timeout: Duration::from_secs(120),
        }
    }
}

/// Seconds to wait before trying again after failed attempt number
/// `attempt` (starting at 1): 30, 60, 120… capped at one hour.
pub fn retry_delay_seconds(attempt: i32) -> i32 {
    let doublings = u32::try_from(attempt.saturating_sub(1)).unwrap_or(0);
    FIRST_RETRY_DELAY_SECONDS
        .checked_mul(2_i32.saturating_pow(doublings))
        .map_or(MAX_RETRY_DELAY_SECONDS, |delay| {
            delay.min(MAX_RETRY_DELAY_SECONDS)
        })
}

/// A job as claimed from the queue, with what is needed to record its outcome.
struct Claim {
    job: ClaimedJob,
    max_attempts: i32,
}

async fn claim(db: &PgPool, worker_name: &str) -> Result<Option<Claim>, sqlx::Error> {
    let row = sqlx::query!(
        r#"update jobs
           set status = 'running', locked_at = now(), locked_by = $1, attempts = attempts + 1
           where id = (
               select id from jobs
               where status = 'pending' and run_at <= now()
               order by run_at, id
               for update skip locked
               limit 1
           )
           returning id as "id: JobId", kind, payload, attempts, max_attempts"#,
        worker_name
    )
    .fetch_optional(db)
    .await?;
    Ok(row.map(|row| Claim {
        job: ClaimedJob {
            id: row.id,
            kind: row.kind,
            payload: row.payload,
            attempt: row.attempts,
        },
        max_attempts: row.max_attempts,
    }))
}

/// Runs the job in its own task, so a panic or a timeout is a failure of
/// this job, not of the worker.
async fn execute<R: JobRunner>(
    runner: &Arc<R>,
    job: ClaimedJob,
    timeout: Duration,
) -> Result<(), JobError> {
    let runner = Arc::clone(runner);
    let task = tokio::spawn(async move { tokio::time::timeout(timeout, runner.run(job)).await });
    match task.await {
        Ok(Ok(outcome)) => outcome,
        Ok(Err(_elapsed)) => Err(JobError::Retryable(format!(
            "timed out after {} s",
            timeout.as_secs()
        ))),
        Err(_join_error) => Err(JobError::Retryable("the job panicked".to_owned())),
    }
}

fn short(message: &str) -> String {
    message.chars().take(MAX_ERROR_LENGTH).collect()
}

/// Records how the attempt ended. Ignored if the job is no longer running
/// (the sweeper recovered it meanwhile).
async fn record_outcome(
    db: &PgPool,
    claim: &Claim,
    outcome: Result<(), JobError>,
) -> Result<(), sqlx::Error> {
    let job = &claim.job;
    let updated = match outcome {
        Ok(()) => {
            tracing::info!(job = %job.id, kind = %job.kind, attempt = job.attempt, "job done");
            sqlx::query!(
                "update jobs set status = 'done', finished_at = now(), locked_at = null,
                     locked_by = null
                 where id = $1 and status = 'running'",
                job.id as JobId
            )
            .execute(db)
            .await?
        }
        Err(JobError::Retryable(message)) if job.attempt < claim.max_attempts => {
            let delay = retry_delay_seconds(job.attempt);
            tracing::warn!(job = %job.id, kind = %job.kind, attempt = job.attempt,
                retry_in_seconds = delay, error = %message, "job failed, will retry");
            sqlx::query!(
                "update jobs set status = 'pending', locked_at = null, locked_by = null,
                     last_error = $2, run_at = now() + $3::int * interval '1 second'
                 where id = $1 and status = 'running'",
                job.id as JobId,
                short(&message),
                delay
            )
            .execute(db)
            .await?
        }
        Err(JobError::Retryable(message) | JobError::Permanent(message)) => {
            tracing::error!(job = %job.id, kind = %job.kind, attempt = job.attempt,
                error = %message, "job abandoned");
            sqlx::query!(
                "update jobs set status = 'dead', finished_at = now(), locked_at = null,
                     locked_by = null, last_error = $2
                 where id = $1 and status = 'running'",
                job.id as JobId,
                short(&message)
            )
            .execute(db)
            .await?
        }
    };
    if updated.rows_affected() == 0 {
        tracing::warn!(job = %job.id, "job was no longer running; outcome not recorded");
    }
    Ok(())
}

/// Claims and runs one job, if one is due.
///
/// Returns `true` if a job was processed, `false` if none was due.
///
/// # Errors
///
/// Returns the database error raised while claiming or recording.
pub async fn process_next<R: JobRunner>(
    db: &PgPool,
    runner: &Arc<R>,
    worker_name: &str,
    settings: &WorkerSettings,
) -> Result<bool, sqlx::Error> {
    let Some(claim) = claim(db, worker_name).await? else {
        return Ok(false);
    };
    let outcome = execute(runner, claim.job.clone(), settings.job_timeout).await;
    record_outcome(db, &claim, outcome).await?;
    Ok(true)
}

/// Processes jobs until `shutdown` is cancelled. A job already started is
/// finished before returning.
pub async fn run_worker<R: JobRunner>(
    db: PgPool,
    runner: Arc<R>,
    worker_name: String,
    settings: WorkerSettings,
    shutdown: CancellationToken,
) {
    tracing::info!(worker = %worker_name, "job worker started");
    while !shutdown.is_cancelled() {
        let idle = match process_next(&db, &runner, &worker_name, &settings).await {
            Ok(processed) => !processed,
            Err(error) => {
                tracing::error!(worker = %worker_name, %error, "job queue unavailable");
                true
            }
        };
        if idle {
            tokio::select! {
                () = tokio::time::sleep(settings.poll_interval) => {}
                () = shutdown.cancelled() => {}
            }
        }
    }
    tracing::info!(worker = %worker_name, "job worker stopped");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_delay_doubles_from_thirty_seconds() {
        let delays: Vec<i32> = (1..=8).map(retry_delay_seconds).collect();
        assert_eq!(delays, vec![30, 60, 120, 240, 480, 960, 1920, 3600]);
    }

    #[test]
    fn retry_delay_never_exceeds_one_hour() {
        assert_eq!(retry_delay_seconds(50), 3600);
        assert_eq!(retry_delay_seconds(i32::MAX), 3600);
    }

    #[test]
    fn long_error_messages_are_cut() {
        assert_eq!(short(&"é".repeat(5000)).chars().count(), MAX_ERROR_LENGTH);
    }
}
