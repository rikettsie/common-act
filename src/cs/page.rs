//! `/cs`: who sits on the conseil syndical, for every member; the history
//! of past mandates for the CS.

use askama::Template;
use axum::extract::State;
use axum::response::{Html, IntoResponse, Response};
use sqlx::PgConnection;

use crate::app::AppState;
use crate::auth::cs_member::has_cs_mandate;
use crate::auth::session::CurrentUser;
use crate::domain::enums::MembershipRole;
use crate::domain::ids::{CommunityId, MembershipId};
use crate::error::AppError;
use crate::layout::{Layout, Section};
use crate::lots::list::display_name;
use crate::routing::CurrentCommunity;

/// A current CS member.
pub(crate) struct CurrentMandate {
    pub(crate) membership_id: MembershipId,
    pub(crate) name: String,
    pub(crate) is_co_member: bool,
    /// The date of the AG that designated them, as « 12/06/2026 ».
    pub(crate) designated_on: String,
}

/// A mandate that has ended.
struct PastMandate {
    name: String,
    designated_on: String,
    ended_on: String,
}

#[derive(Template)]
#[template(path = "cs/page.html")]
struct CsPage {
    layout: Layout,
    members: Vec<CurrentMandate>,
    viewer_is_cs: bool,
    history: Vec<PastMandate>,
}

/// The current CS members of `community`, by name.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn current_mandates(
    conn: &mut PgConnection,
    community: CommunityId,
) -> Result<Vec<CurrentMandate>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"select m.id as "membership_id: MembershipId", m.role as "role: MembershipRole",
                  u.first_name, u.last_name, to_char(c.ag_date, 'DD/MM/YYYY') as "designated_on!"
           from cs_mandates c
           join memberships m on m.id = c.membership_id
           join users u on u.id = m.user_id
           where c.community_id = $1 and c.ended_on is null
           order by u.last_name, u.first_name"#,
        community as CommunityId
    )
    .fetch_all(conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| CurrentMandate {
            membership_id: row.membership_id,
            name: display_name(row.first_name.as_deref(), row.last_name.as_deref()),
            is_co_member: row.role == MembershipRole::CoMember,
            designated_on: row.designated_on,
        })
        .collect())
}

async fn past_mandates(
    conn: &mut PgConnection,
    community: CommunityId,
) -> Result<Vec<PastMandate>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"select u.first_name, u.last_name,
                  to_char(c.ag_date, 'DD/MM/YYYY') as "designated_on!",
                  to_char(c.ended_on, 'DD/MM/YYYY') as "ended_on!"
           from cs_mandates c
           join memberships m on m.id = c.membership_id
           join users u on u.id = m.user_id
           where c.community_id = $1 and c.ended_on is not null
           order by c.ended_on desc, u.last_name"#,
        community as CommunityId
    )
    .fetch_all(conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| PastMandate {
            name: display_name(row.first_name.as_deref(), row.last_name.as_deref()),
            designated_on: row.designated_on,
            ended_on: row.ended_on,
        })
        .collect())
}

/// `GET /cs`.
pub(crate) async fn cs_page(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
) -> Result<Response, AppError> {
    let mut conn = state.db.acquire().await.map_err(AppError::internal)?;
    let viewer_is_cs = has_cs_mandate(&mut *conn, community.id, user.membership_id)
        .await
        .map_err(AppError::internal)?;
    let members = current_mandates(&mut conn, community.id)
        .await
        .map_err(AppError::internal)?;
    let history = if viewer_is_cs {
        past_mandates(&mut conn, community.id)
            .await
            .map_err(AppError::internal)?
    } else {
        Vec::new()
    };
    let page = CsPage {
        layout: Layout::member(&community, &user, viewer_is_cs, Section::Cs),
        members,
        viewer_is_cs,
        history,
    };
    Ok(Html(page.render().map_err(AppError::internal)?).into_response())
}
