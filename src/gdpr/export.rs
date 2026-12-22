//! A person's data, downloaded from their household page (0038, right of
//! access and portability): JSON, a structured format a machine can read
//! (GDPR art. 20).

use axum::extract::State;
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use sqlx::PgConnection;

use crate::app::AppState;
use crate::auth::session::CurrentUser;
use crate::domain::enums::{MembershipRole, SubjectStatus, VoteChoice};
use crate::domain::ids::{MembershipId, UserId};
use crate::error::AppError;
use crate::household::page::Household;
use crate::lots::weight::current_lots_of;
use crate::routing::CurrentCommunity;

/// `GET /household/export`.
pub(crate) async fn export_my_data(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
) -> Result<Response, AppError> {
    if user.role == MembershipRole::Syndic {
        return Err(AppError::NotFound);
    }
    let mut conn = state.db.acquire().await.map_err(AppError::internal)?;
    let household = Household::of(&mut conn, &user)
        .await?
        .ok_or(AppError::NotFound)?;
    let data = json!({
        "exported_on": exported_on(&mut conn).await?,
        "community": community.name,
        "person": person(&mut conn, user.user_id, user.membership_id).await?,
        "lots": lots(&mut conn, household.owner).await?,
        "phone_numbers": phone_numbers(&mut conn, user.membership_id).await?,
        "subjects": subjects(&mut conn, user.membership_id).await?,
        "comments": comments(&mut conn, user.membership_id).await?,
        "votes": votes(&mut conn, household.owner, user.membership_id).await?,
    });
    let body = serde_json::to_string_pretty(&data).map_err(AppError::internal)?;
    Ok((
        [
            (CONTENT_TYPE, "application/json; charset=utf-8"),
            (
                CONTENT_DISPOSITION,
                "attachment; filename=\"mes-donnees-common-act.json\"",
            ),
        ],
        body,
    )
        .into_response())
}

async fn exported_on(conn: &mut PgConnection) -> Result<String, AppError> {
    sqlx::query_scalar!(
        r#"select to_char(now() at time zone 'Europe/Paris', 'YYYY-MM-DD"T"HH24:MI:SS') as "now!""#
    )
    .fetch_one(conn)
    .await
    .map_err(AppError::internal)
}

async fn person(
    conn: &mut PgConnection,
    user: UserId,
    membership: MembershipId,
) -> Result<Value, AppError> {
    let row = sqlx::query!(
        r#"select u.email::text as email, u.first_name, u.last_name,
                  m.role as "role: MembershipRole", m.digest_enabled,
                  to_char(m.joined_at at time zone 'Europe/Paris', 'YYYY-MM-DD') as joined_on
           from users u join memberships m on m.user_id = u.id
           where u.id = $1 and m.id = $2"#,
        user as UserId,
        membership as MembershipId
    )
    .fetch_one(conn)
    .await
    .map_err(AppError::internal)?;
    let role = match row.role {
        MembershipRole::Owner => "owner",
        MembershipRole::CoMember => "co_member",
        MembershipRole::Syndic => "syndic",
    };
    Ok(json!({
        "email": row.email,
        "first_name": row.first_name,
        "last_name": row.last_name,
        "role": role,
        "joined_on": row.joined_on,
        "daily_digest": row.digest_enabled,
    }))
}

async fn lots(conn: &mut PgConnection, owner: MembershipId) -> Result<Value, AppError> {
    let lots = current_lots_of(conn, owner)
        .await
        .map_err(AppError::internal)?;
    Ok(lots
        .into_iter()
        .map(|lot| json!({ "number": lot.number, "general_tantiemes": lot.tantiemes.get() }))
        .collect())
}

async fn phone_numbers(
    conn: &mut PgConnection,
    membership: MembershipId,
) -> Result<Value, AppError> {
    let numbers = sqlx::query_scalar!(
        "select contact_phone_numbers from memberships where id = $1",
        membership as MembershipId
    )
    .fetch_one(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(json!(numbers.unwrap_or_default()))
}

async fn subjects(conn: &mut PgConnection, membership: MembershipId) -> Result<Value, AppError> {
    let rows = sqlx::query!(
        r#"select title, description, status as "status: SubjectStatus",
                  to_char(created_at at time zone 'Europe/Paris', 'YYYY-MM-DD') as "created_on!"
           from subjects where author_membership_id = $1 order by created_at"#,
        membership as MembershipId
    )
    .fetch_all(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(rows
        .into_iter()
        .map(|row| {
            json!({
                "title": row.title,
                "description": row.description,
                "status": crate::subjects::view::status_badge(row.status, None).label,
                "created_on": row.created_on,
            })
        })
        .collect())
}

async fn comments(conn: &mut PgConnection, membership: MembershipId) -> Result<Value, AppError> {
    let rows = sqlx::query!(
        r#"select s.title, c.body, c.thread::text as "thread!",
                  to_char(c.created_at at time zone 'Europe/Paris', 'YYYY-MM-DD HH24:MI') as "written!"
           from comments c join subjects s on s.id = c.subject_id
           where c.author_membership_id = $1 and c.deleted_at is null
           order by c.created_at"#,
        membership as MembershipId
    )
    .fetch_all(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(rows
        .into_iter()
        .map(|row| {
            json!({
                "subject": row.title,
                "thread": row.thread,
                "written": row.written,
                "text": row.body,
            })
        })
        .collect())
}

async fn votes(
    conn: &mut PgConnection,
    household: MembershipId,
    membership: MembershipId,
) -> Result<Value, AppError> {
    let rows = sqlx::query!(
        r#"select s.title, p.question, v.choice as "choice: VoteChoice", v.channel::text as "channel!",
                  v.cast_by_membership_id = $2 as "by_me!",
                  to_char(v.cast_at at time zone 'Europe/Paris', 'YYYY-MM-DD HH24:MI') as "cast!"
           from poll_votes v
           join polls p on p.id = v.poll_id
           join subjects s on s.id = p.subject_id
           where v.owner_membership_id = $1
           order by v.cast_at"#,
        household as MembershipId,
        membership as MembershipId
    )
    .fetch_all(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let choice = match row.choice {
                VoteChoice::Yes => "yes",
                VoteChoice::No => "no",
                VoteChoice::Abstain => "abstain",
            };
            json!({
                "subject": row.title,
                "proposal": row.question,
                "choice": choice,
                "channel": row.channel,
                "cast_by_me": row.by_me,
                "cast": row.cast,
            })
        })
        .collect())
}
