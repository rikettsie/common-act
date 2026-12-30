//! The sweeper: once a minute, finds time-based work that is due and turns
//! it into jobs. Later tickets add their rules (deadlines, reminders,
//! digest) to [`sweep_once`], enqueuing jobs with a `dedup_key`.

use std::sync::Arc;
use std::time::Duration;

use sqlx::{PgConnection, PgPool};
use tokio_util::sync::CancellationToken;

use crate::domain::ids::{CommunityId, MembershipId, PollId, SubjectId};
use crate::feedback::purge_old_feedback;
pub use crate::gdpr::retention::{erase_former_owners, purge_abandoned_subjects};
use crate::jobs::job::{
    InvitationEmail, Job, PollEmail, SubjectEmail, SubjectReminderEmail, enqueue_job,
};
use crate::mail::Mailer;
use crate::monitoring::{AlertChannel, Heartbeat, record_heartbeat, send_alert_if_due};
pub use crate::polls::certify::queue_certification_reminders;
pub use crate::polls::close::close_due_polls;
use crate::storage::DiskStorage;
pub use crate::subjects::digest::queue_digests;

/// An unanswered invitation is reminded once, this many days after it was sent.
const INVITATION_REMINDER_AFTER_DAYS: i32 = 10;
/// After this many days without an answer, an owner is never contacted again.
const NO_CONTACT_AFTER_DAYS: i32 = 90;
/// The CS is reminded of a pending subject from this many days on.
const SUBJECT_REMINDER_AFTER_DAYS: i32 = 2;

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
    /// Invitation reminders queued.
    pub invitation_reminders: u64,
    /// Reminders to the CS about pending subjects queued.
    pub subject_reminders: u64,
    /// Vote reminders to households that have not voted queued.
    pub vote_reminders: u64,
    /// Polls closed because their deadline passed.
    pub closed_polls: u64,
    /// Reminders to CS members who have not decided on a certification.
    pub certification_reminders: u64,
    /// Daily comment digests queued.
    pub digests: u64,
    /// Former owners erased, three months after their last lot was sold.
    pub erased_owners: u64,
    /// Feedback messages older than a year deleted.
    pub purged_feedback: u64,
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
    let invitation_reminders = queue_invitation_reminders(&mut tx).await?;
    let now = time::OffsetDateTime::now_utc();
    let subject_reminders = queue_subject_reminders(&mut tx, now).await?;
    let vote_reminders = queue_vote_reminders(&mut tx, now).await?;
    let closed_polls = close_due_polls(&mut tx, now).await?;
    let certification_reminders = queue_certification_reminders(&mut tx, now).await?;
    let digests = queue_digests(&mut tx, now).await?;
    let erased_owners = erase_former_owners(&mut tx, now).await?;
    let purged_feedback = purge_old_feedback(&mut tx).await?;
    record_heartbeat(&mut tx, Heartbeat::Sweep, now).await?;

    tx.commit().await?;
    Ok(SweepOutcome::Swept(SweepReport {
        recovered,
        abandoned,
        purged,
        invitation_reminders,
        subject_reminders,
        vote_reminders,
        closed_polls,
        certification_reminders,
        digests,
        erased_owners,
        purged_feedback,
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

/// An invitation unanswered after 10 days gets its single reminder, with a
/// new link (`gdpr.md`: one reminder, no contact after 90 days). Marking
/// it reminded in the same statement means it is never queued twice.
async fn queue_invitation_reminders(conn: &mut PgConnection) -> Result<u64, sqlx::Error> {
    let due = sqlx::query!(
        r#"update memberships set invitation_reminded_at = now()
           where status = 'invited' and invitation_reminded_at is null
             and community_id in (select id from communities where suspended_at is null)
             and invited_at <= now() - make_interval(days => $1)
             and invited_at > now() - make_interval(days => $2)
           returning id as "id: MembershipId", community_id as "community_id: CommunityId",
                     (extract(epoch from invited_at) * 1000000)::bigint as "invited_micros!""#,
        INVITATION_REMINDER_AFTER_DAYS,
        NO_CONTACT_AFTER_DAYS
    )
    .fetch_all(&mut *conn)
    .await?;
    for invitation in &due {
        let job = Job::InvitationEmail(InvitationEmail {
            community_id: invitation.community_id,
            membership_id: invitation.id,
            reminder: true,
        });
        // One reminder per invitation: an owner invited again gets their own.
        let dedup = format!(
            "invitation_reminder:{}:{}",
            invitation.id, invitation.invited_micros
        );
        enqueue_job(&mut *conn, &job, Some(&dedup)).await?;
    }
    Ok(due.len() as u64)
}

/// Queues the reminders due at `now`: a subject pending for 2 days or more gets a reminder to the CS once a
/// day, from 9:00 in Paris (`decisions.md`). The dedup key holds the Paris
/// date, so the sweeper running every minute sends one per day. Its author
/// is left out, unless they are alone on the CS and so the only one who can
/// validate it.
/// `now` is a parameter so tests can sweep at a chosen time of day.
pub async fn queue_subject_reminders(
    conn: &mut PgConnection,
    now: time::OffsetDateTime,
) -> Result<u64, sqlx::Error> {
    let due = sqlx::query!(
        r#"select s.id as "subject: SubjectId", s.community_id as "community: CommunityId",
                  m.id as "recipient: MembershipId",
                  (($2::timestamptz at time zone 'Europe/Paris')::date)::text as "today!",
                  extract(day from $2 - s.created_at)::int as "days_waiting!"
           from subjects s
           join cs_mandates c on c.community_id = s.community_id and c.ended_on is null
           join memberships m on m.id = c.membership_id and m.status = 'active'
           where s.status = 'pending' and s.community_id in (select id from communities where suspended_at is null)
             and s.created_at <= $2 - make_interval(days => $1)
             and ($2::timestamptz at time zone 'Europe/Paris')::time >= time '09:00'
             and (m.id <> s.author_membership_id
                  or (select count(*) from cs_mandates o
                      where o.community_id = s.community_id and o.ended_on is null) = 1)"#,
        SUBJECT_REMINDER_AFTER_DAYS,
        now
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut queued = 0;
    for reminder in &due {
        let job = Job::SubjectReminderEmail(SubjectReminderEmail {
            subject: SubjectEmail {
                community_id: reminder.community,
                subject_id: reminder.subject,
                recipient: reminder.recipient,
            },
            days_waiting: reminder.days_waiting,
        });
        let dedup = format!(
            "subject_reminder:{}:{}:{}",
            reminder.subject, reminder.today, reminder.recipient
        );
        if enqueue_job(&mut *conn, &job, Some(&dedup)).await?.is_some() {
            queued += 1;
        }
    }
    Ok(queued)
}

/// Queues email 07 for every owner and active co-member of a household
/// called to vote that has not voted yet, from 9:00 in Paris the day before
/// the last day, until the vote is over (`trmails/07`). The last day is part
/// of the key, so a deadline pushed back brings a new reminder.
///
/// # Errors
///
/// Returns the database error.
pub async fn queue_vote_reminders(
    conn: &mut PgConnection,
    now: time::OffsetDateTime,
) -> Result<u64, sqlx::Error> {
    let due = sqlx::query!(
        r#"select p.id as "poll: PollId", p.community_id as "community: CommunityId",
                  m.id as "recipient: MembershipId",
                  ((p.deadline at time zone 'Europe/Paris')::date - 1)::text as "last_day!"
           from polls p
           join poll_electors e on e.poll_id = p.id
           join memberships m on m.status = 'active'
                              and (m.id = e.owner_membership_id
                                   or (m.owner_membership_id = e.owner_membership_id
                                       and m.role = 'co_member'))
           where p.status = 'open' and p.deadline > $1 and p.community_id in (select id from communities where suspended_at is null)
             and $1 >= ((((p.deadline at time zone 'Europe/Paris')::date - 2)::timestamp
                         + time '09:00') at time zone 'Europe/Paris')
             and not exists (select 1 from poll_votes v
                             where v.poll_id = p.id
                               and v.owner_membership_id = e.owner_membership_id)"#,
        now
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut queued = 0;
    for reminder in &due {
        let job = Job::PollReminderEmail(PollEmail {
            community_id: reminder.community,
            poll_id: reminder.poll,
            recipient: reminder.recipient,
        });
        let dedup = format!(
            "vote_reminder:{}:{}:{}",
            reminder.poll, reminder.last_day, reminder.recipient
        );
        if enqueue_job(&mut *conn, &job, Some(&dedup)).await?.is_some() {
            queued += 1;
        }
    }
    Ok(queued)
}

/// Sweeps once a minute until `shutdown` is cancelled.
pub async fn run_sweeper<M: Mailer>(
    db: PgPool,
    storage: Arc<DiskStorage>,
    alerts: Option<AlertChannel<M>>,
    shutdown: CancellationToken,
) {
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
                    invitation_reminders = report.invitation_reminders,
                    subject_reminders = report.subject_reminders,
                    "sweep done"
                );
            }
            Ok(SweepOutcome::Swept(_) | SweepOutcome::Skipped) => {}
            Err(error) => tracing::error!(%error, "sweep failed"),
        }
        // Files are removed from storage outside the sweep's transaction,
        // once each subject's purge has committed.
        match purge_abandoned_subjects(&db, storage.as_ref(), time::OffsetDateTime::now_utc()).await
        {
            Ok(0) => {}
            Ok(purged) => tracing::info!(purged, "abandoned subjects purged"),
            Err(error) => tracing::error!(%error, "purge of abandoned subjects failed"),
        }
        if let Some(alerts) = &alerts {
            let now = time::OffsetDateTime::now_utc();
            if let Err(error) =
                send_alert_if_due(&db, alerts.mailer.as_ref(), &alerts.to, now).await
            {
                tracing::error!(%error, "operator alert check failed");
            }
        }
    }
    tracing::info!("sweeper stopped");
}
