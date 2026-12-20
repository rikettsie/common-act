//! The sweeper: once a minute, finds time-based work that is due and turns
//! it into jobs. Later tickets add their rules (deadlines, reminders,
//! digest) to [`sweep_once`], enqueuing jobs with a `dedup_key`.

use std::time::Duration;

use sqlx::{PgConnection, PgPool};
use tokio_util::sync::CancellationToken;

/// Time between two sweeps.
const SWEEP_INTERVAL: Duration = Duration::from_secs(60);

/// Advisory lock taken for the duration of a sweep, so two instances of the
/// application (e.g. during a deployment) never sweep at the same time.
pub const SWEEPER_LOCK_KEY: i64 = 0x636f_6d6d_6f6e_6163; // "commonac"

/// What one sweep did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SweepReport {
    /// Stuck jobs put back in the queue.
    pub recovered: u64,
    /// Stuck jobs abandoned because no attempt was left.
    pub abandoned: u64,
    /// Old finished jobs deleted.
    pub purged: u64,
}

/// Whether a sweep ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SweepOutcome {
    /// The sweep ran.
    Swept(SweepReport),
    /// Another instance was sweeping: nothing was done.
    Skipped,
}

/// Runs every sweeper rule once, in one transaction, under the sweeper lock.
///
/// # Errors
///
/// Returns the database error; the transaction is then rolled back.
pub async fn sweep_once(db: &PgPool) -> Result<SweepOutcome, sqlx::Error> {
    let mut tx = db.begin().await?;
    let locked = sqlx::query_scalar!(
        r#"select pg_try_advisory_xact_lock($1) as "locked!""#,
        SWEEPER_LOCK_KEY
    )
    .fetch_one(&mut *tx)
    .await?;
    if !locked {
        return Ok(SweepOutcome::Skipped);
    }

    let abandoned = abandon_stuck_jobs_without_attempts(&mut tx).await?;
    let recovered = recover_stuck_jobs(&mut tx).await?;
    let purged = purge_old_jobs(&mut tx).await?;

    tx.commit().await?;
    Ok(SweepOutcome::Swept(SweepReport {
        recovered,
        abandoned,
        purged,
    }))
}

/// A job `running` for more than 10 minutes belongs to a worker that died.
/// With no attempt left, it is abandoned.
async fn abandon_stuck_jobs_without_attempts(conn: &mut PgConnection) -> Result<u64, sqlx::Error> {
    let result = sqlx::query!(
        "update jobs set status = 'dead', finished_at = now(), locked_at = null,
             locked_by = null, last_error = 'the worker stopped responding'
         where status = 'running' and locked_at < now() - interval '10 minutes'
           and attempts >= max_attempts"
    )
    .execute(conn)
    .await?;
    Ok(result.rows_affected())
}

/// Other stuck jobs go back to the queue, to run again now.
async fn recover_stuck_jobs(conn: &mut PgConnection) -> Result<u64, sqlx::Error> {
    let result = sqlx::query!(
        "update jobs set status = 'pending', locked_at = null, locked_by = null,
             last_error = 'the worker stopped responding', run_at = now()
         where status = 'running' and locked_at < now() - interval '10 minutes'"
    )
    .execute(conn)
    .await?;
    Ok(result.rows_affected())
}

/// Finished jobs are deleted after 30 days; abandoned ones are kept 90 days
/// for inspection after an incident.
async fn purge_old_jobs(conn: &mut PgConnection) -> Result<u64, sqlx::Error> {
    let result = sqlx::query!(
        "delete from jobs
         where (status = 'done' and finished_at < now() - interval '30 days')
            or (status = 'dead' and finished_at < now() - interval '90 days')"
    )
    .execute(conn)
    .await?;
    Ok(result.rows_affected())
}

/// Sweeps once a minute until `shutdown` is cancelled.
pub async fn run_sweeper(db: PgPool, shutdown: CancellationToken) {
    let mut ticks = tokio::time::interval(SWEEP_INTERVAL);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    tracing::info!("sweeper started");
    loop {
        tokio::select! {
            _ = ticks.tick() => {}
            () = shutdown.cancelled() => break,
        }
        match sweep_once(&db).await {
            Ok(SweepOutcome::Swept(report)) if report != SweepReport::default() => {
                tracing::info!(
                    recovered = report.recovered,
                    abandoned = report.abandoned,
                    purged = report.purged,
                    "sweep done"
                );
            }
            Ok(SweepOutcome::Swept(_) | SweepOutcome::Skipped) => {}
            Err(error) => tracing::error!(%error, "sweep failed"),
        }
    }
    tracing::info!("sweeper stopped");
}
