//! The daily comment digest (0035): from 19:00 in Paris, each member who
//! wants it learns how many comments were posted since the last digest on
//! the subjects they can see, never what they say nor who wrote them.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::http::StatusCode;
use common_act::jobs::sweeper::queue_digests;
use common_act::mail::OutgoingEmail;
use sqlx::PgPool;
use support::web::{app, get, post_form, send_queued_emails, sign_in};
use time::OffsetDateTime;
use uuid::Uuid;

/// Alice wrote « Interphone » (public) and a private subject; Bob is the
/// CS; Carol and her co-member Cara are owners; Dan turned the digest off.
/// Today at 18:00: Bob commented twice on « Interphone » and once on the
/// private subject, Alice once on « Interphone ».
struct Building {
    community: Uuid,
    carol: Uuid,
    interphone: Uuid,
}

async fn building(db: &PgPool) -> Building {
    let community = support::community(db, "demo").await;
    let alice = support::owner(db, community.id, "alice@example.test").await;
    let bob = support::owner(db, community.id, "bob@example.test").await;
    let carol = support::owner(db, community.id, "carol@example.test").await;
    support::co_member(db, community.id, carol, "cara@example.test").await;
    let dan = support::owner(db, community.id, "dan@example.test").await;
    support::syndic(db, community.id, "gestion@cabinet.test").await;
    support::cs_mandate(db, &community, bob).await.unwrap();
    sqlx::query("update memberships set joined_at = now() - interval '30 days'")
        .execute(db)
        .await
        .unwrap();
    sqlx::query("update memberships set digest_enabled = false where id = $1")
        .bind(dan)
        .execute(db)
        .await
        .unwrap();
    let interphone = support::public_subject(db, community.id, alice, "Interphone", 10, true).await;
    let private = support::private_subject(db, community.id, alice, "Voisin", &[], true).await;
    for (subject, author) in [
        (interphone, bob),
        (interphone, bob),
        (private, bob),
        (interphone, alice),
    ] {
        comment(
            db,
            community.id,
            subject,
            author,
            "members",
            "Texte du commentaire",
        )
        .await;
    }
    Building {
        community: community.id,
        carol,
        interphone,
    }
}

/// A comment posted today at 18:00 in Paris.
async fn comment(
    db: &PgPool,
    community: Uuid,
    subject: Uuid,
    author: Uuid,
    thread: &str,
    body: &str,
) {
    sqlx::query(
        "insert into comments (community_id, subject_id, author_membership_id, thread, body,
                               created_at)
         values ($1, $2, $3, $4::comment_thread, $5,
                 (((now() at time zone 'Europe/Paris')::date + time '18:00')
                  at time zone 'Europe/Paris'))",
    )
    .bind(community)
    .bind(subject)
    .bind(author)
    .bind(thread)
    .bind(body)
    .execute(db)
    .await
    .unwrap();
}

/// Today, `days` later, at `time` in Paris.
async fn at(db: &PgPool, days: i32, time: &str) -> OffsetDateTime {
    sqlx::query_scalar(
        "select ((((now() at time zone 'Europe/Paris')::date + $1)::timestamp + $2::time)
                 at time zone 'Europe/Paris')",
    )
    .bind(days)
    .bind(time)
    .fetch_one(db)
    .await
    .unwrap()
}

async fn sweep(db: &PgPool, now: OffsetDateTime) -> u64 {
    let mut conn = db.acquire().await.unwrap();
    queue_digests(&mut conn, now).await.unwrap()
}

fn email_to<'a>(emails: &'a [OutgoingEmail], address: &str) -> &'a OutgoingEmail {
    emails
        .iter()
        .find(|email| email.to.email.to_string() == address)
        .unwrap_or_else(|| panic!("no digest to {address}"))
}

#[sqlx::test]
async fn the_digest_goes_out_once_a_day_from_seven_pm(db: PgPool) {
    building(&db).await;
    assert_eq!(sweep(&db, at(&db, 0, "18:59").await).await, 0);
    assert_eq!(
        sweep(&db, at(&db, 0, "19:00").await).await,
        4,
        "Alice, Bob, Carol and Cara; not Dan, nor the Syndic"
    );
    assert_eq!(sweep(&db, at(&db, 0, "19:01").await).await, 0, "once a day");
}

#[sqlx::test]
async fn a_member_learns_how_many_comments_others_posted_but_not_what_they_say(db: PgPool) {
    building(&db).await;
    sweep(&db, at(&db, 0, "19:00").await).await;
    let emails = send_queued_emails(&db).await;
    let alice = email_to(&emails, "alice@example.test");
    assert_eq!(alice.subject, "3 nouveaux commentaires à demo");
    assert!(
        alice.text.contains("Interphone : 2 nouveaux commentaires"),
        "{}",
        alice.text
    );
    assert!(
        alice
            .text
            .contains("Un sujet privé auquel vous participez : 1 nouveau commentaire")
    );
    assert!(!alice.text.contains("Voisin"), "no private title");
    assert!(
        !alice.text.contains("Texte du commentaire"),
        "never the text"
    );
    assert!(!alice.text.contains("Test User"), "never the authors");
    assert!(alice.text.contains("/household"), "where to turn it off");
}

#[sqlx::test]
async fn a_member_hears_only_of_the_subjects_they_can_see_and_not_of_their_own_comments(
    db: PgPool,
) {
    building(&db).await;
    sweep(&db, at(&db, 0, "19:00").await).await;
    let emails = send_queued_emails(&db).await;
    let carol = email_to(&emails, "carol@example.test");
    assert_eq!(carol.subject, "3 nouveaux commentaires à demo");
    assert!(
        !carol.text.contains("sujet privé"),
        "Carol is not in the private subject"
    );
    let bob = email_to(&emails, "bob@example.test");
    assert_eq!(
        bob.subject, "1 nouveau commentaire à demo",
        "Bob's own do not count"
    );
}

#[sqlx::test]
async fn nothing_new_means_no_digest(db: PgPool) {
    building(&db).await;
    sweep(&db, at(&db, 0, "19:00").await).await;
    send_queued_emails(&db).await;
    sweep(&db, at(&db, 1, "19:00").await).await;
    assert!(
        send_queued_emails(&db).await.is_empty(),
        "the same comments never count twice"
    );
}

#[sqlx::test]
async fn the_thread_with_the_syndic_counts_too(db: PgPool) {
    let building = building(&db).await;
    let syndic: Uuid = sqlx::query_scalar("select id from memberships where role = 'syndic'")
        .fetch_one(&db)
        .await
        .unwrap();
    sqlx::query("update subjects set syndic_visible_at = now() where id = $1")
        .bind(building.interphone)
        .execute(&db)
        .await
        .unwrap();
    comment(
        &db,
        building.community,
        building.interphone,
        syndic,
        "syndic",
        "Nous passons lundi.",
    )
    .await;
    sweep(&db, at(&db, 0, "19:00").await).await;
    let emails = send_queued_emails(&db).await;
    assert!(
        email_to(&emails, "carol@example.test")
            .text
            .contains("Interphone : 4 nouveaux commentaires")
    );
}

#[sqlx::test]
async fn a_member_turns_the_digest_off_on_their_household_page(db: PgPool) {
    let building = building(&db).await;
    let cookie = sign_in(&db, building.carol).await;
    let page = get(&app(&db), "demo", "/household", Some(&cookie))
        .await
        .body;
    assert!(page.contains("name=\"digest\" value=\"on\" checked"));
    let reply = post_form(&app(&db), "demo", "/household/digest", &cookie, &[]).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    let enabled: bool = sqlx::query_scalar("select digest_enabled from memberships where id = $1")
        .bind(building.carol)
        .fetch_one(&db)
        .await
        .unwrap();
    assert!(!enabled);
    sweep(&db, at(&db, 0, "19:00").await).await;
    let emails = send_queued_emails(&db).await;
    assert!(
        emails
            .iter()
            .all(|email| email.to.email.to_string() != "carol@example.test")
    );
}
