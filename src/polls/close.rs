//! Closing polls (0029): once a poll's deadline passes, the sweeper
//! freezes its results, opens the CS certification motion and queues
//! email 08 to the CS, all in one transaction.

use serde_json::json;
use sqlx::PgConnection;

use crate::cs::motions::MOTION_DAYS;
use crate::domain::enums::PollOutcome;
use crate::domain::ids::{CommunityId, MembershipId, PollId, SubjectId};
use crate::domain::poll_outcome::Tally;
use crate::domain::tantiemes::TantiemesTotal;
use crate::jobs::job::{Job, PollEmail, enqueue_job};

/// How an outcome reads, in emails, on the subject page and in its
/// history.
pub(crate) fn outcome_label(outcome: PollOutcome) -> &'static str {
    match outcome {
        PollOutcome::Adopted => "proposition adoptée",
        PollOutcome::Rejected => "proposition rejetée",
        PollOutcome::RejectedNoVotes => "proposition rejetée, aucun vote exprimé",
    }
}

/// The outcome as the subject history stores it.
pub(crate) fn outcome_code(outcome: PollOutcome) -> &'static str {
    match outcome {
        PollOutcome::Adopted => "adopted",
        PollOutcome::Rejected => "rejected",
        PollOutcome::RejectedNoVotes => "rejected_no_votes",
    }
}

/// Closes every open poll whose deadline is past at `now`, and returns how
/// many. Polls are locked and skipped if another transaction holds them.
///
/// # Errors
///
/// Returns the database error.
pub async fn close_due_polls(
    conn: &mut PgConnection,
    now: time::OffsetDateTime,
) -> Result<u64, sqlx::Error> {
    let due = sqlx::query!(
        r#"select id as "id: PollId", community_id as "community: CommunityId",
                  subject_id as "subject: SubjectId"
           from polls
           where status = 'open' and deadline <= $1
             and community_id in (select id from communities where suspended_at is null)
           for update skip locked"#,
        now
    )
    .fetch_all(&mut *conn)
    .await?;
    for poll in &due {
        close_poll(&mut *conn, poll.community, poll.subject, poll.id, now).await?;
    }
    Ok(due.len() as u64)
}

async fn close_poll(
    conn: &mut PgConnection,
    community: CommunityId,
    subject: SubjectId,
    poll: PollId,
    now: time::OffsetDateTime,
) -> Result<(), sqlx::Error> {
    let totals = sqlx::query!(
        r#"select coalesce(sum(e.weight) filter (where v.choice = 'yes'), 0)::bigint as "yes!",
                  coalesce(sum(e.weight) filter (where v.choice = 'no'), 0)::bigint as "no!",
                  coalesce(sum(e.weight) filter (where v.choice = 'abstain'), 0)::bigint as "abstain!",
                  coalesce(sum(e.weight), 0)::bigint as "total!",
                  count(v.poll_id)::int as "voted!", count(*)::int as "called!"
           from poll_electors e
           left join poll_votes v on v.poll_id = e.poll_id
                                 and v.owner_membership_id = e.owner_membership_id
           where e.poll_id = $1"#,
        poll as PollId
    )
    .fetch_one(&mut *conn)
    .await?;
    let tally = Tally {
        yes: total(totals.yes)?,
        no: total(totals.no)?,
        abstain: total(totals.abstain)?,
    };
    let outcome = tally.outcome();
    sqlx::query!(
        "update polls
         set status = 'closed', closed_at = $2, outcome = $3, yes_weight = $4, no_weight = $5,
             abstain_weight = $6, total_weight = $7, households_voted = $8, households_total = $9
         where id = $1",
        poll as PollId,
        now,
        outcome as PollOutcome,
        totals.yes,
        totals.no,
        totals.abstain,
        totals.total,
        totals.voted,
        totals.called
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "insert into subject_events (community_id, subject_id, actor_kind, kind, data, created_at)
         values ($1, $2, 'system', 'poll_closed', $3, $4)",
        community as CommunityId,
        subject as SubjectId,
        json!({ "poll_id": poll, "outcome": outcome_code(outcome) }),
        now
    )
    .execute(&mut *conn)
    .await?;
    open_certification(conn, community, subject, poll, now).await
}

/// Opens the certification motion and tells each CS member; with no CS
/// member in office, nobody can certify, so the poll just stays closed.
async fn open_certification(
    conn: &mut PgConnection,
    community: CommunityId,
    subject: SubjectId,
    poll: PollId,
    now: time::OffsetDateTime,
) -> Result<(), sqlx::Error> {
    let cs = sqlx::query_scalar!(
        r#"select m.id as "id: MembershipId"
           from cs_mandates c
           join memberships m on m.id = c.membership_id and m.status = 'active'
           where c.community_id = $1 and c.ended_on is null"#,
        community as CommunityId
    )
    .fetch_all(&mut *conn)
    .await?;
    let Ok(cs_size) = i16::try_from(cs.len()) else {
        return Err(sqlx::Error::Protocol(
            "CS too large for a motion".to_owned(),
        ));
    };
    if cs_size == 0 {
        tracing::warn!("poll closed with no CS member in office: no certification motion");
        return Ok(());
    }
    sqlx::query!(
        "insert into cs_motions (community_id, subject_id, poll_id, kind, cs_size,
                                 majority_required, created_at, deadline)
         values ($1, $2, $3, 'poll_certification', $4::smallint, $4::smallint / 2 + 1, $5,
                 ((($5::timestamptz at time zone 'Europe/Paris')::date + $6::int + 1)::timestamp
                  at time zone 'Europe/Paris'))",
        community as CommunityId,
        subject as SubjectId,
        poll as PollId,
        cs_size,
        now,
        MOTION_DAYS
    )
    .execute(&mut *conn)
    .await?;
    for member in cs {
        let job = Job::PollClosedEmail(PollEmail {
            community_id: community,
            poll_id: poll,
            recipient: member,
        });
        enqueue_job(
            &mut *conn,
            &job,
            Some(&format!("poll_closed:{poll}:{member}")),
        )
        .await?;
    }
    Ok(())
}

/// A tantièmes total read back from the database, never negative.
fn total(value: i64) -> Result<TantiemesTotal, sqlx::Error> {
    TantiemesTotal::new(value).map_err(|error| sqlx::Error::Decode(Box::new(error)))
}
