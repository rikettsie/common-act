//! The community's history (`community_events`): append-only, one row per
//! change, holding identifiers and values, never email addresses or names.

use axum::Router;
use axum::routing::get;
use serde_json::Value;
use sqlx::PgConnection;

use crate::app::AppState;
use crate::domain::ids::{CommunityId, UserId};

pub(crate) mod describe;
pub(crate) mod page;

/// The history page.
pub(crate) fn routes() -> Router<AppState> {
    Router::new().route("/history", get(page::history_page))
}

/// Identifies a row of `community_events`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, sqlx::Type, serde::Serialize, serde::Deserialize,
)]
#[sqlx(transparent)]
#[serde(transparent)]
pub struct CommunityEventId(i64);

impl CommunityEventId {
    /// The row's number.
    pub fn get(self) -> i64 {
        self.0
    }
}

/// A change recorded in a community's history. The database checks the
/// stored names against its own list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(test, derive(strum::EnumIter))]
pub(crate) enum CommunityEvent {
    /// A lot was created, with its tantièmes and owner.
    LotAdded,
    /// A lot's tantièmes were corrected.
    TantiemesChanged,
    /// A lot changed hands, or got its first owner.
    OwnershipChanged,
    /// An owner was invited.
    MemberInvited,
    /// An owner accepted their invitation.
    MemberJoined,
    /// An owner declined their invitation.
    MemberDeclined,
    /// An owner who had declined asked to come back (0042).
    MemberReturnRequested,
    /// An owner left without a lot was removed.
    MemberRemoved,
    /// An owner invited a co-member.
    CoMemberAdded,
    /// A co-member was removed, or their invitation cancelled.
    CoMemberRemoved,
    /// A CS mandate started (designated by a general assembly).
    CsMandateStarted,
    /// A CS mandate ended.
    CsMandateEnded,
    /// A community setting changed: `{field, old, new}`.
    SettingChanged,
    /// A Syndic contact was added or removed: `{action, membership_id}`.
    SyndicChanged,
    /// An owner's phone numbers changed (0041): `{membership_id}`, never the
    /// numbers themselves.
    PhoneNumbersChanged,
    /// The CS corrected an owner's name or address (0052):
    /// `{membership_id, fields}`, never the values.
    OwnerDetailsChanged,
    /// The CS changed the contact book (0056): `{contact_id, name, change}`,
    /// never a person's details.
    ContactChanged,
}

impl CommunityEvent {
    fn kind(self) -> &'static str {
        match self {
            Self::LotAdded => "lot_added",
            Self::TantiemesChanged => "tantiemes_changed",
            Self::OwnershipChanged => "ownership_changed",
            Self::MemberInvited => "member_invited",
            Self::MemberJoined => "member_joined",
            Self::MemberDeclined => "member_declined",
            Self::MemberReturnRequested => "member_return_requested",
            Self::MemberRemoved => "member_removed",
            Self::CoMemberAdded => "co_member_added",
            Self::CoMemberRemoved => "co_member_removed",
            Self::CsMandateStarted => "cs_mandate_started",
            Self::CsMandateEnded => "cs_mandate_ended",
            Self::SettingChanged => "setting_changed",
            Self::SyndicChanged => "syndic_changed",
            Self::PhoneNumbersChanged => "phone_numbers_changed",
            Self::OwnerDetailsChanged => "owner_details_changed",
            Self::ContactChanged => "contact_changed",
        }
    }
}

/// Records `event`, done by the member whose account is `actor`, and
/// returns its identifier.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn record_member_event(
    conn: &mut PgConnection,
    community: CommunityId,
    actor: UserId,
    event: CommunityEvent,
    data: Value,
) -> Result<CommunityEventId, sqlx::Error> {
    sqlx::query_scalar!(
        r#"insert into community_events (community_id, actor_kind, actor_user_id, kind, data)
           values ($1, 'member', $2, $3, $4)
           returning id as "id: CommunityEventId""#,
        community as CommunityId,
        actor as UserId,
        event.kind(),
        data
    )
    .fetch_one(conn)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::PgPool;
    use strum::IntoEnumIterator;

    #[sqlx::test]
    async fn every_event_kind_is_accepted_by_the_database(db: PgPool) {
        let definition: String = sqlx::query_scalar(
            "select pg_get_constraintdef(oid) from pg_constraint where conname = 'community_events_kind'",
        )
        .fetch_one(&db)
        .await
        .unwrap();
        for event in CommunityEvent::iter() {
            assert!(
                definition.contains(&format!("'{}'", event.kind())),
                "{event:?} is missing from community_events_kind"
            );
        }
    }
}
