//! `/household`: the household's lots and tantièmes, and its co-member.

use askama::Template;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};
use sqlx::PgConnection;

use crate::app::AppState;
use crate::auth::session::CurrentUser;
use crate::domain::enums::{MembershipRole, MembershipStatus};
use crate::domain::ids::MembershipId;
use crate::domain::tantiemes::TantiemesTotal;
use crate::error::AppError;
use crate::household::phones::numbers_of;
use crate::layout::{Layout, Section};
use crate::lots::list::display_name;
use crate::lots::weight::{OwnedLot, current_lots_of};
use crate::routing::CurrentCommunity;

/// The household of the signed-in member.
pub(crate) struct Household {
    /// The owner's membership: the household's voting unit.
    pub(crate) owner: MembershipId,
    /// Whether the signed-in member is that owner (and may manage it).
    pub(crate) viewer_is_owner: bool,
}

impl Household {
    /// The household of `user`; `None` for a Syndic contact.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub(crate) async fn of(
        conn: &mut PgConnection,
        user: &CurrentUser,
    ) -> Result<Option<Self>, AppError> {
        match user.role {
            MembershipRole::Owner => Ok(Some(Self {
                owner: user.membership_id,
                viewer_is_owner: true,
            })),
            MembershipRole::CoMember => {
                let owner = sqlx::query_scalar!(
                    r#"select owner_membership_id as "owner!: MembershipId"
                       from memberships where id = $1"#,
                    user.membership_id as MembershipId
                )
                .fetch_one(conn)
                .await
                .map_err(AppError::internal)?;
                Ok(Some(Self {
                    owner,
                    viewer_is_owner: false,
                }))
            }
            MembershipRole::Syndic => Ok(None),
        }
    }
}

/// The household's co-member, invited or active.
pub(crate) struct CoMember {
    pub(crate) name: String,
    pub(crate) active: bool,
    pub(crate) invited_on: Option<String>,
}

/// The co-member of `owner`, if one is invited or active.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn co_member_of(
    conn: &mut PgConnection,
    owner: MembershipId,
) -> Result<Option<CoMember>, AppError> {
    let row = sqlx::query!(
        r#"select m.status as "status: MembershipStatus",
                  u.first_name, u.last_name,
                  to_char(m.invited_at at time zone 'Europe/Paris', 'DD/MM/YYYY') as invited_on
           from memberships m
           join users u on u.id = m.user_id
           where m.owner_membership_id = $1 and m.role = 'co_member'
             and m.status in ('invited', 'active')"#,
        owner as MembershipId
    )
    .fetch_optional(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(row.map(|row| CoMember {
        name: display_name(row.first_name.as_deref(), row.last_name.as_deref()),
        active: row.status == MembershipStatus::Active,
        invited_on: row.invited_on,
    }))
}

#[derive(Template)]
#[template(path = "household/page.html")]
struct HouseholdPage {
    layout: Layout,
    owner_name: String,
    viewer_is_owner: bool,
    lots: Vec<OwnedLot>,
    total: TantiemesTotal,
    co_member: Option<CoMember>,
    form: CoMemberForm,
    errors: Vec<String>,
    /// The owner's phone numbers, one per line, as stored or as typed.
    phone_numbers: String,
    phone_errors: Vec<String>,
    /// Whether the viewer receives the daily comment digest.
    digest_enabled: bool,
}

/// What the household page shows besides what is stored: a form as typed
/// and why it was refused.
#[derive(Debug, Default)]
pub(crate) struct HouseholdShown {
    pub(crate) form: CoMemberForm,
    pub(crate) errors: Vec<String>,
    /// The phone numbers as typed, when they were refused.
    pub(crate) phones_draft: Option<String>,
    pub(crate) phone_errors: Vec<String>,
}

/// The add-a-co-member form, as typed.
#[derive(Debug, Default, serde::Deserialize)]
pub(crate) struct CoMemberForm {
    pub(crate) first_name: String,
    pub(crate) last_name: String,
    pub(crate) email: String,
}

/// `GET /household`.
pub(crate) async fn household_page(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
) -> Result<Response, AppError> {
    render_household(
        &state,
        community,
        &user,
        CoMemberForm::default(),
        Vec::new(),
    )
    .await
}

/// The household page, with the co-member form as typed and why it was
/// refused.
pub(crate) async fn render_household(
    state: &AppState,
    community: CurrentCommunity,
    user: &CurrentUser,
    form: CoMemberForm,
    errors: Vec<String>,
) -> Result<Response, AppError> {
    let shown = HouseholdShown {
        form,
        errors,
        ..HouseholdShown::default()
    };
    render_household_page(state, community, user, shown).await
}

/// The household page, with `shown` (a refused form, for instance).
///
/// # Errors
///
/// Returns [`AppError::NotFound`] for the Syndic, or the database error.
pub(crate) async fn render_household_page(
    state: &AppState,
    community: CurrentCommunity,
    user: &CurrentUser,
    shown: HouseholdShown,
) -> Result<Response, AppError> {
    let mut conn = state.db.acquire().await.map_err(AppError::internal)?;
    let household = Household::of(&mut conn, user)
        .await?
        .ok_or(AppError::NotFound)?;
    let owner_name = sqlx::query!(
        "select u.first_name, u.last_name from memberships m join users u on u.id = m.user_id
         where m.id = $1",
        household.owner as MembershipId
    )
    .fetch_one(&mut *conn)
    .await
    .map(|row| display_name(row.first_name.as_deref(), row.last_name.as_deref()))
    .map_err(AppError::internal)?;
    let lots = current_lots_of(&mut *conn, household.owner)
        .await
        .map_err(AppError::internal)?;
    let total =
        TantiemesTotal::sum(lots.iter().map(|lot| lot.tantiemes)).map_err(AppError::internal)?;
    let phone_numbers = match shown.phones_draft {
        Some(draft) => draft,
        None if household.viewer_is_owner => numbers_of(&mut conn, community.id, household.owner)
            .await?
            .join("\n"),
        None => String::new(),
    };
    let status = if shown.errors.is_empty() && shown.phone_errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    let layout = Layout::for_viewer(state, &community, Some(user), Section::Household).await?;
    let page = HouseholdPage {
        layout,
        owner_name,
        viewer_is_owner: household.viewer_is_owner,
        lots,
        total,
        co_member: co_member_of(&mut conn, household.owner).await?,
        form: shown.form,
        errors: shown.errors,
        phone_numbers,
        phone_errors: shown.phone_errors,
        digest_enabled: sqlx::query_scalar!(
            "select digest_enabled from memberships where id = $1",
            user.membership_id as MembershipId
        )
        .fetch_one(&mut *conn)
        .await
        .map_err(AppError::internal)?,
    };
    Ok((status, Html(page.render().map_err(AppError::internal)?)).into_response())
}

/// The digest setting, as the checkbox sends it: present when checked.
#[derive(Debug, Default, serde::Deserialize)]
pub(crate) struct DigestForm {
    #[serde(default)]
    digest: Option<String>,
}

/// `POST /household/digest`: the viewer turns the daily comment digest on
/// or off, for themselves.
pub(crate) async fn save_digest(
    State(state): State<AppState>,
    user: CurrentUser,
    axum::Form(form): axum::Form<DigestForm>,
) -> Result<Response, AppError> {
    if user.role == crate::domain::enums::MembershipRole::Syndic {
        return Err(AppError::NotFound);
    }
    sqlx::query!(
        "update memberships set digest_enabled = $2 where id = $1",
        user.membership_id as MembershipId,
        form.digest.as_deref() == Some("on")
    )
    .execute(&state.db)
    .await
    .map_err(AppError::internal)?;
    Ok(axum::response::Redirect::to("/household#digest").into_response())
}
