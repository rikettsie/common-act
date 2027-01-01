//! One identifier type per table, so the compiler rejects mixing them up
//! (passing a `PollId` where a `SubjectId` is expected).
//!
//! Identifiers are created by the database (`uuidv7()`), never in Rust.

/// Defines a UUID-backed identifier type for one table.
macro_rules! define_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, Hash, sqlx::Type, serde::Serialize, serde::Deserialize,
        )]
        #[sqlx(transparent)]
        #[serde(transparent)]
        pub struct $name(uuid::Uuid);

        impl $name {
            /// The identifier as a bare UUID, for queries over several.
            pub fn as_uuid(self) -> uuid::Uuid {
                self.0
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                self.0.fmt(f)
            }
        }

        impl std::str::FromStr for $name {
            type Err = uuid::Error;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                uuid::Uuid::parse_str(s).map(Self)
            }
        }
    };
}

define_id!(
    /// Identifies a row of `users`.
    UserId
);
define_id!(
    /// Identifies a row of `communities`.
    CommunityId
);
define_id!(
    /// Identifies a row of `memberships`.
    MembershipId
);
define_id!(
    /// Identifies a row of `cs_mandates`.
    CsMandateId
);
define_id!(
    /// Identifies a row of `tantieme_keys`.
    TantiemeKeyId
);
define_id!(
    /// Identifies a row of `lots`.
    LotId
);
define_id!(
    /// Identifies a row of `lot_ownerships`.
    LotOwnershipId
);
define_id!(
    /// Identifies a row of `subjects`.
    SubjectId
);
define_id!(
    /// Identifies a row of `tags`.
    TagId
);
define_id!(
    /// Identifies a row of `comments`.
    CommentId
);
define_id!(
    /// Identifies a row of `stored_files`.
    StoredFileId
);
define_id!(
    /// Identifies a row of `polls`.
    PollId
);
define_id!(
    /// Identifies a row of `cs_motions`.
    CsMotionId
);
define_id!(
    /// Identifies a row of `syndic_handoffs`.
    SyndicHandoffId
);
define_id!(
    /// Identifies a row of `contacts` (0056).
    ContactId
);
define_id!(
    /// Identifies a row of `contact_people` (0056).
    ContactPersonId
);

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "0193f6a2-7b1c-7d3e-8f40-123456789abc";

    #[test]
    fn identifier_round_trips_through_its_text_form() {
        let id: SubjectId = SAMPLE.parse().unwrap();
        assert_eq!(id.to_string(), SAMPLE);
    }

    #[test]
    fn malformed_identifier_is_rejected() {
        assert!("not-a-uuid".parse::<PollId>().is_err());
    }
}
