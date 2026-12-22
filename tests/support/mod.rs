//! Fictional, consistent test data for database tests.

#![allow(
    dead_code,
    unreachable_pub,
    reason = "helpers shared by every test crate, each of which uses only some of them"
)]

pub mod web;

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

/// The name of the constraint a database error violated, if any.
pub fn violated_constraint<T>(result: Result<T, sqlx::Error>) -> Option<String> {
    match result {
        Err(sqlx::Error::Database(error)) => error.constraint().map(str::to_owned),
        _ => None,
    }
}

/// The SQLSTATE code of a database error, if any.
pub fn sqlstate<T>(result: Result<T, sqlx::Error>) -> Option<String> {
    match result {
        Err(sqlx::Error::Database(error)) => error.code().map(|code| code.into_owned()),
        _ => None,
    }
}

/// A community with one platform admin who created it.
pub struct Community {
    pub id: Uuid,
    pub admin_user: Uuid,
}

pub async fn user(db: &PgPool, email: &str) -> Uuid {
    sqlx::query_scalar(
        "insert into users (email, first_name, last_name) values ($1, 'Test', 'User') returning id",
    )
    .bind(email)
    .fetch_one(db)
    .await
    .expect("insert user")
}

pub async fn community(db: &PgPool, subdomain: &str) -> Community {
    let admin_user = user(db, &format!("admin@{subdomain}.test")).await;
    let id = sqlx::query_scalar(
        "insert into communities (name, subdomain, created_by) values ($1, $1, $2) returning id",
    )
    .bind(subdomain)
    .bind(admin_user)
    .fetch_one(db)
    .await
    .expect("insert community");
    Community { id, admin_user }
}

/// An active owner membership in `community`.
pub async fn owner(db: &PgPool, community: Uuid, email: &str) -> Uuid {
    let user = user(db, email).await;
    sqlx::query_scalar(
        "insert into memberships (community_id, user_id, role, status, joined_at)
         values ($1, $2, 'owner', 'active', now()) returning id",
    )
    .bind(community)
    .bind(user)
    .fetch_one(db)
    .await
    .expect("insert owner")
}

/// An active co-member of `owner`.
pub async fn co_member(db: &PgPool, community: Uuid, owner: Uuid, email: &str) -> Uuid {
    let user = user(db, email).await;
    sqlx::query_scalar(
        "insert into memberships (community_id, user_id, role, owner_membership_id, status, joined_at)
         values ($1, $2, 'co_member', $3, 'active', now()) returning id",
    )
    .bind(community)
    .bind(user)
    .bind(owner)
    .fetch_one(db)
    .await
    .expect("insert co-member")
}

/// An active Syndic contact.
pub async fn syndic(db: &PgPool, community: Uuid, email: &str) -> Uuid {
    let user = user(db, email).await;
    sqlx::query_scalar(
        "insert into memberships (community_id, user_id, role, status, joined_at, digest_enabled)
         values ($1, $2, 'syndic', 'active', now(), false) returning id",
    )
    .bind(community)
    .bind(user)
    .fetch_one(db)
    .await
    .expect("insert syndic")
}

pub async fn cs_mandate(
    db: &PgPool,
    community: &Community,
    membership: Uuid,
) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar(
        "insert into cs_mandates (community_id, membership_id, ag_date, created_by)
         values ($1, $2, current_date, $3) returning id",
    )
    .bind(community.id)
    .bind(membership)
    .bind(community.admin_user)
    .fetch_one(db)
    .await
}

/// A subject in `pending` status.
pub async fn subject(db: &PgPool, community: Uuid, author: Uuid, visibility: &str) -> Uuid {
    sqlx::query_scalar(
        "insert into subjects (community_id, author_membership_id, title, description, visibility)
         values ($1, $2, 'Fuite au sous-sol', 'Les canalisations fuient.', $3::subject_visibility)
         returning id",
    )
    .bind(community)
    .bind(author)
    .bind(visibility)
    .fetch_one(db)
    .await
    .expect("insert subject")
}

/// Moves a pending subject to `open`, validated by `cs_member`.
pub async fn open_subject(db: &PgPool, subject: Uuid, cs_member: Uuid) {
    sqlx::query(
        "update subjects set status = 'open', opened_at = now(), opened_by_membership_id = $2
         where id = $1",
    )
    .bind(subject)
    .bind(cs_member)
    .execute(db)
    .await
    .expect("open subject");
}

pub async fn poll(
    db: &PgPool,
    community: Uuid,
    subject: Uuid,
    created_by: Uuid,
) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar(
        "insert into polls (community_id, subject_id, question, deadline, created_by)
         values ($1, $2, 'Remplacer la canalisation ?', now() + interval '7 days', $3)
         returning id",
    )
    .bind(community)
    .bind(subject)
    .bind(created_by)
    .fetch_one(db)
    .await
}

/// Adds `owner` to the poll's electors with `weight` tantièmes.
pub async fn elector(db: &PgPool, community: Uuid, poll: Uuid, owner: Uuid, weight: i32) {
    sqlx::query(
        "insert into poll_electors (poll_id, owner_membership_id, community_id, weight)
         values ($1, $2, $3, $4)",
    )
    .bind(poll)
    .bind(owner)
    .bind(community)
    .bind(weight)
    .execute(db)
    .await
    .expect("insert elector");
}

pub async fn vote(
    db: &PgPool,
    community: Uuid,
    poll: Uuid,
    owner: Uuid,
    cast_by: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "insert into poll_votes
             (poll_id, owner_membership_id, community_id, choice, channel, cast_by_membership_id)
         values ($1, $2, $3, 'yes', 'app', $4)
         on conflict (poll_id, owner_membership_id)
         do update set choice = excluded.choice, cast_by_membership_id = excluded.cast_by_membership_id",
    )
    .bind(poll)
    .bind(owner)
    .bind(community)
    .bind(cast_by)
    .execute(db)
    .await
    .map(|_| ())
}

pub async fn comment(db: &PgPool, community: Uuid, subject: Uuid, author: Uuid) -> Uuid {
    sqlx::query_scalar(
        "insert into comments (community_id, subject_id, author_membership_id, body)
         values ($1, $2, $3, 'Je suis d''accord.') returning id",
    )
    .bind(community)
    .bind(subject)
    .bind(author)
    .fetch_one(db)
    .await
    .expect("insert comment")
}

pub async fn comment_file(
    db: &PgPool,
    community: Uuid,
    subject: Uuid,
    comment: Uuid,
    uploader: Uuid,
) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar(
        "insert into stored_files
             (community_id, purpose, subject_id, comment_id, uploaded_by_membership_id,
              storage_key, original_name, content_type, size_bytes, sha256)
         values ($1, 'attachment', $2, $3, $4, gen_random_uuid()::text, 'photo.jpg',
                 'image/jpeg', 1024, sha256('x'))
         returning id",
    )
    .bind(community)
    .bind(subject)
    .bind(comment)
    .bind(uploader)
    .fetch_one(db)
    .await
}

/// Switches `conn` to the application role for the rest of its session.
pub async fn act_as_app_role(conn: &mut PgConnection) {
    sqlx::query("set role common_act_app")
        .execute(conn)
        .await
        .expect("set role");
}

/// A lot weighing `amount` general tantièmes (the `general` key is created
/// on first use, as opening a community does).
pub async fn lot(db: &PgPool, community: Uuid, number: &str, amount: i32) -> Uuid {
    let key: Uuid = sqlx::query_scalar(
        "insert into tantieme_keys (community_id, code, label)
         values ($1, 'general', 'Tantièmes généraux')
         on conflict (community_id, code) do update set label = excluded.label
         returning id",
    )
    .bind(community)
    .fetch_one(db)
    .await
    .expect("insert general key");
    let lot =
        sqlx::query_scalar("insert into lots (community_id, number) values ($1, $2) returning id")
            .bind(community)
            .bind(number)
            .fetch_one(db)
            .await
            .expect("insert lot");
    sqlx::query(
        "insert into lot_tantiemes (lot_id, key_id, community_id, amount) values ($1, $2, $3, $4)",
    )
    .bind(lot)
    .bind(key)
    .bind(community)
    .bind(amount)
    .execute(db)
    .await
    .expect("insert lot tantiemes");
    lot
}

/// `owner` owns `lot` from `from` until `until` (open-ended if `None`);
/// both are timestamps such as `'2024-03-01'`.
pub async fn ownership(
    db: &PgPool,
    community: Uuid,
    lot: Uuid,
    owner: Uuid,
    from: &str,
    until: Option<&str>,
) {
    sqlx::query(
        "insert into lot_ownerships (community_id, lot_id, owner_membership_id, valid_during)
         values ($1, $2, $3, tstzrange($4::timestamptz, $5::timestamptz))",
    )
    .bind(community)
    .bind(lot)
    .bind(owner)
    .bind(from)
    .bind(until)
    .execute(db)
    .await
    .expect("insert ownership");
}

/// An owner imported from the Syndic's list, not invited yet.
pub async fn listed_owner(db: &PgPool, community: Uuid, email: &str) -> Uuid {
    let user = user(db, email).await;
    sqlx::query_scalar(
        "insert into memberships (community_id, user_id, role, status, invited_at)
         values ($1, $2, 'owner', 'listed', null) returning id",
    )
    .bind(community)
    .bind(user)
    .fetch_one(db)
    .await
    .expect("insert listed owner")
}

/// Names the community's data controller, as the platform admin does.
pub async fn data_controller(db: &PgPool, community: Uuid) {
    sqlx::query(
        "update communities set data_controller_name = 'Paul Président',
             data_controller_email = 'president@example.test' where id = $1",
    )
    .bind(community)
    .execute(db)
    .await
    .expect("set data controller");
}

/// A public subject by `author`, created `days_ago` days ago; `opened`
/// moves it to `open`, validated by the author for simplicity.
/// A private subject of `author`, `opened` or still pending, with
/// `participants` (memberships) added by the author.
pub async fn private_subject(
    db: &PgPool,
    community: Uuid,
    author: Uuid,
    title: &str,
    participants: &[Uuid],
    opened: bool,
) -> Uuid {
    let subject: Uuid = sqlx::query_scalar(
        "insert into subjects (community_id, author_membership_id, title, description, visibility,
                               status, opened_at, opened_by_membership_id)
         values ($1, $2, $3, 'Texte privé.', 'private',
                 case when $4 then 'open'::subject_status else 'pending'::subject_status end,
                 case when $4 then now() end, case when $4 then $2 end)
         returning id",
    )
    .bind(community)
    .bind(author)
    .bind(title)
    .bind(opened)
    .fetch_one(db)
    .await
    .expect("insert private subject");
    for participant in participants {
        sqlx::query(
            "insert into subject_participants (subject_id, membership_id, community_id, added_by)
             values ($1, $2, $3, $4)",
        )
        .bind(subject)
        .bind(participant)
        .bind(community)
        .bind(author)
        .execute(db)
        .await
        .expect("insert participant");
    }
    subject
}

pub async fn public_subject(
    db: &PgPool,
    community: Uuid,
    author: Uuid,
    title: &str,
    days_ago: i32,
    opened: bool,
) -> Uuid {
    sqlx::query_scalar(
        "insert into subjects (community_id, author_membership_id, title, description, visibility,
                               created_at, status, opened_at, opened_by_membership_id)
         values ($1, $2, $3, 'Première ligne.\n\nSecond paragraphe.', 'public',
                 now() - make_interval(days => $4),
                 case when $5 then 'open'::subject_status else 'pending'::subject_status end,
                 case when $5 then now() end, case when $5 then $2 end)
         returning id",
    )
    .bind(community)
    .bind(author)
    .bind(title)
    .bind(days_ago)
    .bind(opened)
    .fetch_one(db)
    .await
    .expect("insert subject")
}
