//! The owner adds a co-member to their household. Refused when the
//! household already has one, when the address already belongs to a member
//! of the community or said « ce n'est pas moi », and after 3 invitations
//! in 24 hours (otherwise adding and cancelling in a loop would make us
//! email any address).

use axum::Form;
use axum::extract::State;
use axum::response::{IntoResponse, Redirect, Response};
use serde_json::json;
use sqlx::PgConnection;

use crate::admin::{PersonName, find_or_create_user};
use crate::app::AppState;
use crate::auth::session::{CurrentUser, revoke_member_access};
use crate::domain::enums::{MembershipRole, MembershipStatus};
use crate::domain::ids::{CommunityId, MembershipId, UserId};
use crate::error::AppError;
use crate::history::{CommunityEvent, record_member_event};
use crate::household::page::{CoMemberForm, co_member_of, render_household};
use crate::jobs::job::{CO_MEMBER_INVITATION_EMAIL, CoMemberInvitationEmail, Job, enqueue_job};
use crate::lots::fields;
use crate::routing::CurrentCommunity;

/// Co-member invitations an owner may send per 24 hours.
const MAX_INVITATIONS_PER_DAY: i64 = 3;

/// `POST /household/co-member`.
pub(crate) async fn add_co_member(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Form(form): Form<CoMemberForm>,
) -> Result<Response, AppError> {
    if user.role != MembershipRole::Owner {
        return Err(AppError::Forbidden);
    }
    let first_name = fields::person_name(&form.first_name, "Prénom");
    let last_name = fields::person_name(&form.last_name, "Nom");
    let email = fields::email(&form.email);
    let (name, email) = match (first_name, last_name, email) {
        (Ok(first_name), Ok(last_name), Ok(email)) => (
            PersonName {
                first_name,
                last_name,
            },
            email,
        ),
        (first_name, last_name, email) => {
            let errors = [first_name.err(), last_name.err(), email.err()]
                .into_iter()
                .flatten()
                .collect();
            return render_household(&state, community, &user, form, errors).await;
        }
    };

    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    // One owner adding twice at once: the second waits, then sees the first.
    sqlx::query!(
        "select id from memberships where id = $1 for update",
        user.membership_id as MembershipId
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    if let Err(refusal) = check_allowed(&mut tx, community.id, user.membership_id, &email).await? {
        drop(tx);
        return render_household(&state, community, &user, form, vec![refusal]).await;
    }

    let invitee = find_or_create_user(&mut tx, &email, Some(&name))
        .await
        .map_err(AppError::internal)?;
    let co_member = invited_co_member(
        &mut tx,
        community.id,
        user.membership_id,
        invitee,
        user.user_id,
    )
    .await?;
    record_member_event(
        &mut tx,
        community.id,
        user.user_id,
        CommunityEvent::CoMemberAdded,
        json!({ "membership_id": co_member, "owner_membership_id": user.membership_id }),
    )
    .await
    .map_err(AppError::internal)?;
    let job = Job::CoMemberInvitationEmail(CoMemberInvitationEmail {
        community_id: community.id,
        membership_id: co_member,
        owner_membership_id: user.membership_id,
    });
    enqueue_job(&mut *tx, &job, None)
        .await
        .map_err(AppError::internal)?;
    tx.commit().await.map_err(AppError::internal)?;
    tracing::info!("co-member invited");
    Ok(Redirect::to("/household").into_response())
}

/// Why this owner cannot invite `email` now, if they cannot.
async fn check_allowed(
    conn: &mut PgConnection,
    community: CommunityId,
    owner: MembershipId,
    email: &lettre::Address,
) -> Result<Result<(), String>, AppError> {
    if co_member_of(conn, owner).await?.is_some() {
        return Ok(Err(
            "Votre foyer a déjà un co-membre : annulez l'invitation ou retirez-le d'abord."
                .to_owned(),
        ));
    }
    let recent = sqlx::query_scalar!(
        r#"select count(*) as "count!" from jobs
           where kind = $1 and payload->>'owner_membership_id' = $2
             and created_at > now() - interval '24 hours'"#,
        CO_MEMBER_INVITATION_EMAIL,
        owner.to_string()
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    if recent >= MAX_INVITATIONS_PER_DAY {
        tracing::warn!("co-member invitation: daily limit reached");
        return Ok(Err(format!(
            "Vous avez déjà envoyé {MAX_INVITATIONS_PER_DAY} invitations aujourd'hui : réessayez demain."
        )));
    }
    let existing = sqlx::query!(
        r#"select m.role as "role: MembershipRole", m.status as "status: MembershipStatus",
                  m.owner_membership_id as "owner: MembershipId"
           from memberships m join users u on u.id = m.user_id
           where m.community_id = $1 and u.email = $2::text::citext"#,
        community as CommunityId,
        email.to_string()
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    Ok(match existing {
        None => Ok(()),
        Some(member) if member.status == MembershipStatus::Declined => Err(
            "Cette adresse a déjà refusé une invitation : elle ne peut plus être ajoutée."
                .to_owned(),
        ),
        Some(member)
            if member.role == MembershipRole::CoMember
                && member.owner == Some(owner)
                && member.status == MembershipStatus::Removed =>
        {
            Ok(())
        }
        Some(_) => Err(
            "Cette personne est déjà membre de la copropriété : elle ne peut pas être aussi co-membre."
                .to_owned(),
        ),
    })
}

/// The co-member's membership, `invited`: reused if they were this
/// household's co-member before, created otherwise.
async fn invited_co_member(
    conn: &mut PgConnection,
    community: CommunityId,
    owner: MembershipId,
    invitee: UserId,
    invited_by: UserId,
) -> Result<MembershipId, AppError> {
    sqlx::query_scalar!(
        r#"insert into memberships
               (community_id, user_id, role, owner_membership_id, status, invited_at, invited_by)
           values ($1, $2, 'co_member', $3, 'invited', now(), $4)
           on conflict (community_id, user_id) do update
               set status = 'invited', invited_at = now(), invited_by = excluded.invited_by,
                   removed_at = null, joined_at = null
               where memberships.role = 'co_member' and memberships.owner_membership_id = $3
                 and memberships.status = 'removed'
           returning id as "id: MembershipId""#,
        community as CommunityId,
        invitee as UserId,
        owner as MembershipId,
        invited_by as UserId
    )
    .fetch_one(conn)
    .await
    .map_err(AppError::internal)
}

/// `POST /household/co-member/remove`: cancels a pending invitation, or
/// removes the active co-member.
pub(crate) async fn remove_household_co_member(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
) -> Result<Response, AppError> {
    if user.role != MembershipRole::Owner {
        return Err(AppError::Forbidden);
    }
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    if co_member_has_cs_mandate(&mut tx, user.membership_id).await? {
        drop(tx);
        let refusal = "Votre co-membre est membre du conseil syndical : le conseil syndical doit d'abord mettre fin à son mandat.";
        return render_household(
            &state,
            community,
            &user,
            CoMemberForm::default(),
            vec![refusal.to_owned()],
        )
        .await;
    }
    if remove_co_member(&mut tx, community.id, user.membership_id, user.user_id)
        .await?
        .is_none()
    {
        return Err(AppError::NotFound);
    }
    tx.commit().await.map_err(AppError::internal)?;
    tracing::info!("co-member removed");
    Ok(Redirect::to("/household").into_response())
}

/// Whether `owner`'s co-member holds a current CS mandate: they cannot be
/// removed until it ends, or the CS would count a member who left.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn co_member_has_cs_mandate(
    conn: &mut PgConnection,
    owner: MembershipId,
) -> Result<bool, AppError> {
    sqlx::query_scalar!(
        r#"select exists (
               select 1 from memberships m
               join cs_mandates c on c.membership_id = m.id and c.ended_on is null
               where m.owner_membership_id = $1 and m.role = 'co_member'
                 and m.status in ('invited', 'active')
           ) as "exists!""#,
        owner as MembershipId
    )
    .fetch_one(conn)
    .await
    .map_err(AppError::internal)
}

/// Removes `owner`'s co-member, invited or active, if any: their access
/// ends at once. Returns the removed membership.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn remove_co_member(
    conn: &mut PgConnection,
    community: CommunityId,
    owner: MembershipId,
    actor: UserId,
) -> Result<Option<MembershipId>, AppError> {
    let removed = sqlx::query!(
        r#"update memberships set status = 'removed', removed_at = now()
           where community_id = $1 and owner_membership_id = $2 and role = 'co_member'
             and status in ('invited', 'active')
           returning id as "id: MembershipId", user_id as "user_id: UserId""#,
        community as CommunityId,
        owner as MembershipId
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    let Some(removed) = removed else {
        return Ok(None);
    };
    revoke_member_access(conn, removed.user_id, community).await?;
    record_member_event(
        conn,
        community,
        actor,
        CommunityEvent::CoMemberRemoved,
        json!({ "membership_id": removed.id, "owner_membership_id": owner }),
    )
    .await
    .map_err(AppError::internal)?;
    Ok(Some(removed.id))
}
