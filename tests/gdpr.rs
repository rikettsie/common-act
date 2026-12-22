//! GDPR features (0038): a person downloads their data and erases their
//! account; votes and decisions stay in the register, pseudonymized; the
//! sweeper erases former owners three months after their last lot was
//! sold, and purges subjects abandoned two years ago.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::body::Body;
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE, COOKIE, HOST};
use axum::http::{Request, StatusCode};
use common_act::admin::{ErasureOutcome, erase_account};
use common_act::jobs::sweeper::{erase_former_owners, purge_abandoned_subjects};
use common_act::storage::{DiskStorage, Storage, StorageKey};
use http_body_util::BodyExt;
use serde_json::Value;
use sqlx::PgPool;
use support::web::{app, get, post_form, sign_in};
use tower::ServiceExt;
use uuid::Uuid;

/// Alice owns lot 12 and sits on the CS, with her co-member Ana; Bob is on
/// the CS too; Dan owns a lot. Alice proposed « Interphone », commented on
/// it, and her household voted yes on its poll.
struct Building {
    community: support::Community,
    alice: Uuid,
    ana: Uuid,
    dan: Uuid,
    subject: Uuid,
}

async fn building(db: &PgPool) -> Building {
    let community = support::community(db, "demo").await;
    let alice = support::owner(db, community.id, "alice@example.test").await;
    let ana = support::co_member(db, community.id, alice, "ana@example.test").await;
    let bob = support::owner(db, community.id, "bob@example.test").await;
    let dan = support::owner(db, community.id, "dan@example.test").await;
    for member in [alice, bob] {
        support::cs_mandate(db, &community, member).await.unwrap();
    }
    let lot = support::lot(db, community.id, "12", 300).await;
    support::ownership(db, community.id, lot, alice, "2020-01-01", None).await;
    sqlx::query("update memberships set contact_phone_numbers = '{0612345678}' where id = $1")
        .bind(alice)
        .execute(db)
        .await
        .unwrap();
    let subject = support::public_subject(db, community.id, alice, "Interphone", 3, true).await;
    sqlx::query(
        "insert into comments (community_id, subject_id, author_membership_id, body)
         values ($1, $2, $3, 'Mon commentaire sur l''interphone.')",
    )
    .bind(community.id)
    .bind(subject)
    .bind(alice)
    .execute(db)
    .await
    .unwrap();
    let poll = support::poll(db, community.id, subject, alice)
        .await
        .unwrap();
    support::elector(db, community.id, poll, alice, 300).await;
    support::vote(db, community.id, poll, alice, alice)
        .await
        .unwrap();
    Building {
        community,
        alice,
        ana,
        dan,
        subject,
    }
}

async fn user_email(db: &PgPool, membership: Uuid) -> Option<String> {
    sqlx::query_scalar(
        "select u.email::text from memberships m join users u on u.id = m.user_id where m.id = $1",
    )
    .bind(membership)
    .fetch_one(db)
    .await
    .unwrap()
}

#[sqlx::test]
async fn a_person_downloads_their_data_as_json(db: PgPool) {
    let building = building(&db).await;
    let cookie = sign_in(&db, building.alice).await;
    let response = app(&db)
        .oneshot(
            Request::get("/household/export")
                .header(HOST, "demo.localhost")
                .header(COOKIE, cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let header = |name| {
        response
            .headers()
            .get(name)
            .map(|value| value.to_str().unwrap().to_owned())
            .unwrap_or_default()
    };
    assert!(header(CONTENT_TYPE).starts_with("application/json"));
    assert!(header(CONTENT_DISPOSITION).starts_with("attachment"));
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let data: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(data["person"]["email"], "alice@example.test");
    assert_eq!(data["lots"][0]["number"], "12");
    assert_eq!(data["phone_numbers"][0], "0612345678");
    assert_eq!(data["subjects"][0]["title"], "Interphone");
    assert_eq!(
        data["comments"][0]["text"],
        "Mon commentaire sur l'interphone."
    );
    assert_eq!(data["votes"][0]["choice"], "yes");
}

#[sqlx::test]
async fn erasing_an_account_keeps_votes_and_comments_but_no_trace_of_the_person(db: PgPool) {
    let building = building(&db).await;
    let cookie = sign_in(&db, building.alice).await;
    let page = get(&app(&db), "demo", "/account/delete", Some(&cookie)).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("Supprimer mon compte"));
    assert!(page.body.contains("restent"), "it says what stays");

    let reply = post_form(&app(&db), "demo", "/account/delete", &cookie, &[]).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert!(reply.body.contains("Votre compte est supprimé"));

    assert_eq!(user_email(&db, building.alice).await, None, "anonymized");
    assert_eq!(
        user_email(&db, building.ana).await,
        None,
        "her co-member goes too"
    );
    let (status, phones, mandates): (String, Option<Vec<String>>, i64) = sqlx::query_as(
        "select m.status::text, m.contact_phone_numbers,
                (select count(*) from cs_mandates c
                 where c.membership_id = m.id and c.ended_on is null)
         from memberships m where m.id = $1",
    )
    .bind(building.alice)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!((status.as_str(), phones, mandates), ("removed", None, 0));
    assert_eq!(
        get(&app(&db), "demo", "/household", Some(&cookie))
            .await
            .status,
        StatusCode::SEE_OTHER,
        "signed out: the session is gone"
    );
    let votes: i64 = sqlx::query_scalar("select count(*) from poll_votes")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(votes, 1, "the household's vote stays in the register");
    let page = get(
        &app(&db),
        "demo",
        &format!("/subjects/{}", building.subject),
        Some(&sign_in(&db, building.dan).await),
    )
    .await
    .body;
    assert!(page.contains("Mon commentaire sur l&#39;interphone."));
    assert!(page.contains("Ancien copropriétaire"));
    let events: Vec<String> =
        sqlx::query_scalar("select data::text from community_events where kind = 'account_erased'")
            .fetch_all(&db)
            .await
            .unwrap();
    assert_eq!(events.len(), 2, "Alice and Ana");
    assert!(
        events
            .iter()
            .all(|data| !data.contains("alice") && !data.contains("ana@"))
    );
}

#[sqlx::test]
async fn the_platform_admin_erases_an_account_on_request(db: PgPool) {
    let building = building(&db).await;
    let admin: String = sqlx::query_scalar(
        "insert into platform_admins (user_id)
         select id from users where email = 'admin@demo.test'
         returning (select email::text from users where email = 'admin@demo.test')",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    let outcome = erase_account(
        &db,
        &"dan@example.test".parse().unwrap(),
        &admin.parse().unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(outcome, ErasureOutcome::Erased { memberships: 1 });
    assert_eq!(user_email(&db, building.dan).await, None);
    let again = erase_account(
        &db,
        &"dan@example.test".parse().unwrap(),
        &admin.parse().unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(again, ErasureOutcome::NoSuchAccount);
}

#[sqlx::test]
async fn former_owners_are_erased_three_months_after_their_last_lot_was_sold(db: PgPool) {
    let building = building(&db).await;
    let community = building.community.id;
    let sold = |months: i32| {
        let db = db.clone();
        async move {
            let owner = support::owner(&db, community, &format!("sold{months}@example.test")).await;
            let lot = support::lot(&db, community, &format!("L{months}"), 100).await;
            sqlx::query(
            "insert into lot_ownerships (community_id, lot_id, owner_membership_id, valid_during)
             values ($1, $2, $3, tstzrange('2020-01-01', now() - make_interval(months => $4)))",
        )
        .bind(community)
        .bind(lot)
        .bind(owner)
        .bind(months)
        .execute(&db)
        .await
        .unwrap();
            owner
        }
    };
    let four_months = sold(4).await;
    let two_months = sold(2).await;
    let mut conn = db.acquire().await.unwrap();
    let erased = erase_former_owners(&mut conn, time::OffsetDateTime::now_utc())
        .await
        .unwrap();
    assert_eq!(
        erased, 1,
        "not Dan, who never had a lot, nor Alice, who still has one"
    );
    assert_eq!(user_email(&db, four_months).await, None);
    assert!(user_email(&db, two_months).await.is_some());
    assert!(user_email(&db, building.dan).await.is_some());
}

#[sqlx::test]
async fn subjects_abandoned_two_years_ago_are_purged_with_their_files(db: PgPool) {
    let building = building(&db).await;
    let community = building.community.id;
    let root = std::env::temp_dir().join(format!(
        "common-act-purge-{}",
        StorageKey::generate().unwrap().as_str()
    ));
    let storage = DiskStorage::new(&root);
    let abandoned = |years: i32, title: &'static str| {
        let db = db.clone();
        let storage = storage.clone();
        async move {
            let subject =
                support::public_subject(&db, community, building.alice, title, 1, true).await;
            sqlx::query(
                "update subjects set status = 'abandoned', abandon_reason = 'Doublon.',
                                     closed_at = now() - make_interval(years => $2)
                 where id = $1",
            )
            .bind(subject)
            .bind(years)
            .execute(&db)
            .await
            .unwrap();
            let comment: Uuid = sqlx::query_scalar(
                "insert into comments (community_id, subject_id, author_membership_id, body)
                 values ($1, $2, $3, 'Une photo.') returning id",
            )
            .bind(community)
            .bind(subject)
            .bind(building.alice)
            .fetch_one(&db)
            .await
            .unwrap();
            let key = StorageKey::generate().unwrap();
            storage.put(&key, b"%PDF-1.4").await.unwrap();
            sqlx::query(
                "insert into stored_files (community_id, purpose, subject_id, comment_id,
                                           uploaded_by_membership_id, storage_key, original_name,
                                           content_type, size_bytes, sha256)
                 values ($1, 'attachment', $2, $3, $4, $5, 'devis.pdf', 'application/pdf', 8,
                         sha256('x'::bytea))",
            )
            .bind(community)
            .bind(subject)
            .bind(comment)
            .bind(building.alice)
            .bind(key.as_str())
            .execute(&db)
            .await
            .unwrap();
            sqlx::query(
                "insert into subject_events (community_id, subject_id, actor_kind, kind)
                 values ($1, $2, 'system', 'abandoned')",
            )
            .bind(community)
            .bind(subject)
            .execute(&db)
            .await
            .unwrap();
            (subject, key)
        }
    };
    let (old, old_file) = abandoned(3, "Vieux sujet").await;
    let (recent, recent_file) = abandoned(1, "Sujet récent").await;
    let purged = purge_abandoned_subjects(&db, &storage, time::OffsetDateTime::now_utc())
        .await
        .unwrap();
    assert_eq!(purged, 1);
    let (comments, files, events): (i64, i64, i64) = sqlx::query_as(
        "select (select count(*) from comments where subject_id = $1),
                (select count(*) from stored_files where subject_id = $1),
                (select count(*) from subject_events where subject_id = $1)",
    )
    .bind(old)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(
        (comments, files, events),
        (0, 0, 0),
        "its comments, files and history go"
    );
    let subjects: i64 = sqlx::query_scalar("select count(*) from subjects where id in ($1, $2)")
        .bind(old)
        .bind(recent)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(subjects, 1, "only the old one goes");
    assert!(storage.get(&old_file).await.is_err(), "its file is removed");
    assert!(storage.get(&recent_file).await.is_ok());
    std::fs::remove_dir_all(&root).unwrap();
}
