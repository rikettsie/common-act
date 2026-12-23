//! The read-only permalink (0037): the author or the CS shares a public
//! subject with anyone holding the link, which shows no more than the
//! Syndic sees, only the turnout during the vote, and never a name.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::http::StatusCode;
use common_act::jobs::sweeper::close_due_polls;
use sqlx::PgPool;
use support::web::{Reply, app, get, post_form, sign_in};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

/// Alice Martin proposed « Ascenseur », opened and voted on: her household
/// voted, Dan's not yet. Carol sits on the CS; Sam is the Syndic. Dan wrote
/// in the discussion, the Syndic in the thread with the CS.
struct Building {
    community: support::Community,
    alice: Uuid,
    carol: Uuid,
    dan: Uuid,
    syndic: Uuid,
    subject: Uuid,
    poll: Uuid,
}

async fn building(db: &PgPool) -> Building {
    let community = support::community(db, "demo").await;
    let alice = support::owner(db, community.id, "alice@example.test").await;
    let carol = support::owner(db, community.id, "carol@example.test").await;
    let dan = support::owner(db, community.id, "dan@example.test").await;
    let syndic = support::syndic(db, community.id, "syndic@example.test").await;
    support::cs_mandate(db, &community, carol).await.unwrap();
    sqlx::query(
        "update users set first_name = 'Alice', last_name = 'Martin'
         where id = (select user_id from memberships where id = $1)",
    )
    .bind(alice)
    .execute(db)
    .await
    .unwrap();
    let subject = support::public_subject(db, community.id, alice, "Ascenseur", 3, true).await;
    for (author, thread, body) in [
        (dan, "members", "Je préfère l'entreprise Durand."),
        (syndic, "syndic", "Devis de 4 000 euros en pièce jointe."),
    ] {
        sqlx::query(
            "insert into comments (community_id, subject_id, author_membership_id, body, thread)
             values ($1, $2, $3, $4, $5::comment_thread)",
        )
        .bind(community.id)
        .bind(subject)
        .bind(author)
        .bind(body)
        .bind(thread)
        .execute(db)
        .await
        .unwrap();
    }
    let poll = support::poll(db, community.id, subject, carol)
        .await
        .unwrap();
    support::elector(db, community.id, poll, alice, 300).await;
    support::elector(db, community.id, poll, dan, 200).await;
    support::vote(db, community.id, poll, alice, alice)
        .await
        .unwrap();
    Building {
        community,
        alice,
        carol,
        dan,
        syndic,
        subject,
        poll,
    }
}

impl Building {
    async fn act(&self, db: &PgPool, member: Uuid, action: &str) -> Reply {
        let cookie = sign_in(db, member).await;
        post_form(
            &app(db),
            "demo",
            &format!("/subjects/{}/permalink", self.subject),
            &cookie,
            &[("action", action)],
        )
        .await
    }

    async fn token(&self, db: &PgPool) -> Option<Uuid> {
        sqlx::query_scalar("select permalink_token from subjects where id = $1")
            .bind(self.subject)
            .fetch_one(db)
            .await
            .unwrap()
    }

    async fn enabled(&self, db: &PgPool) -> Uuid {
        let reply = self.act(db, self.alice, "enable").await;
        assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
        self.token(db).await.expect("a token once enabled")
    }

    async fn member_page(&self, db: &PgPool, member: Uuid) -> String {
        let cookie = sign_in(db, member).await;
        get(
            &app(db),
            "demo",
            &format!("/subjects/{}", self.subject),
            Some(&cookie),
        )
        .await
        .body
    }
}

async fn public_page(db: &PgPool, token: Uuid) -> Reply {
    get(&app(db), "demo", &format!("/p/{token}"), None).await
}

async fn events(db: &PgPool, subject: Uuid, kind: &str) -> i64 {
    sqlx::query_scalar(
        "select count(*) from subject_events where subject_id = $1 and kind::text = $2",
    )
    .bind(subject)
    .bind(kind)
    .fetch_one(db)
    .await
    .unwrap()
}

#[sqlx::test]
async fn the_author_shares_a_subject_and_the_link_shows_the_turnout_only(db: PgPool) {
    let b = building(&db).await;
    assert!(
        b.member_page(&db, b.alice)
            .await
            .contains("Activer le lien")
    );

    let token = b.enabled(&db).await;
    assert_eq!(events(&db, b.subject, "permalink_enabled").await, 1);
    let shown = b.member_page(&db, b.alice).await;
    assert!(shown.contains(&format!("/p/{token}")), "the link is shown");
    assert!(shown.contains("visible par toute personne qui a le lien"));

    let page = public_page(&db, token).await;
    assert_eq!(page.status, StatusCode::OK);
    for expected in [
        "Ascenseur",
        "Première ligne.",
        "Remplacer la canalisation ?",
        "1 foyer sur 2 a voté",
        "Se connecter pour participer",
    ] {
        assert!(page.body.contains(expected), "missing « {expected} »");
    }
    for hidden in [
        "tantièmes",
        "Oui :",
        "entreprise Durand",
        "Devis de 4 000",
        "Alice",
        "Martin",
        "Test User",
        "Activer le lien",
    ] {
        assert!(!page.body.contains(hidden), "« {hidden} » must not show");
    }
}

#[sqlx::test]
async fn the_link_page_is_not_indexed_nor_cached_nor_referred(db: PgPool) {
    let b = building(&db).await;
    let page = public_page(&db, b.enabled(&db).await).await;
    let header = |name: &str| page.headers.get(name).unwrap().to_str().unwrap().to_owned();
    assert_eq!(header("x-robots-tag"), "noindex");
    assert_eq!(header("referrer-policy"), "no-referrer");
    assert_eq!(header("cache-control"), "no-store");
    assert!(
        page.body
            .contains(r#"<meta name="robots" content="noindex">"#)
    );
}

#[sqlx::test]
async fn a_revoked_link_stays_dead_and_a_new_one_differs(db: PgPool) {
    let b = building(&db).await;
    let first = b.enabled(&db).await;

    let reply = b.act(&db, b.carol, "revoke").await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "the CS revokes it");
    assert_eq!(b.token(&db).await, None);
    assert_eq!(events(&db, b.subject, "permalink_revoked").await, 1);
    let dead = public_page(&db, first).await;
    assert_eq!(dead.status, StatusCode::NOT_FOUND);
    assert!(dead.body.contains("Lien inactif"));

    let second = b.enabled(&db).await;
    assert_ne!(second, first);
    assert_eq!(public_page(&db, first).await.status, StatusCode::NOT_FOUND);
    assert_eq!(public_page(&db, second).await.status, StatusCode::OK);
}

#[sqlx::test]
async fn only_the_author_or_the_cs_manages_the_link(db: PgPool) {
    let b = building(&db).await;
    assert!(!b.member_page(&db, b.dan).await.contains("Activer le lien"));
    for member in [b.dan, b.syndic] {
        let reply = b.act(&db, member, "enable").await;
        assert_ne!(reply.status, StatusCode::SEE_OTHER);
        assert_eq!(b.token(&db).await, None);
    }
    let reply = b.act(&db, b.carol, "enable").await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "the CS may too");
}

#[sqlx::test]
async fn a_pending_or_private_subject_has_no_link(db: PgPool) {
    let b = building(&db).await;
    let pending = support::public_subject(&db, b.community.id, b.alice, "Vélos", 1, false).await;
    let private = support::private_subject(&db, b.community.id, b.alice, "Litige", &[], true).await;
    let cookie = sign_in(&db, b.alice).await;
    for subject in [pending, private] {
        let page = get(
            &app(&db),
            "demo",
            &format!("/subjects/{subject}"),
            Some(&cookie),
        )
        .await;
        assert!(!page.body.contains("Activer le lien"));
        let reply = post_form(
            &app(&db),
            "demo",
            &format!("/subjects/{subject}/permalink"),
            &cookie,
            &[("action", "enable")],
        )
        .await;
        assert_ne!(reply.status, StatusCode::SEE_OTHER);
        let token: Option<Uuid> =
            sqlx::query_scalar("select permalink_token from subjects where id = $1")
                .bind(subject)
                .fetch_one(&db)
                .await
                .unwrap();
        assert_eq!(token, None);
    }
}

#[sqlx::test]
async fn after_the_vote_the_link_shows_the_provisional_result(db: PgPool) {
    let b = building(&db).await;
    let token = b.enabled(&db).await;
    let deadline: OffsetDateTime = sqlx::query_scalar("select deadline from polls where id = $1")
        .bind(b.poll)
        .fetch_one(&db)
        .await
        .unwrap();
    let mut conn = db.acquire().await.unwrap();
    close_due_polls(&mut conn, deadline + Duration::minutes(1))
        .await
        .unwrap();

    let page = public_page(&db, token).await;
    assert!(page.body.contains("Résultat"), "{}", page.body);
    assert!(page.body.contains("provisoire"));
    assert!(page.body.contains("Oui :"), "the final tallies show");
    assert!(!page.body.contains("Alice"));
}

#[sqlx::test]
async fn a_handed_subject_shows_the_request_to_the_syndic(db: PgPool) {
    let b = building(&db).await;
    let token = b.enabled(&db).await;
    sqlx::query(
        "update subjects set status = 'decided', decision_outcome = 'adopted', closed_at = now()
         where id = $1",
    )
    .bind(b.subject)
    .execute(&db)
    .await
    .unwrap();
    let mut tx = db.begin().await.unwrap();
    sqlx::query(
        "update subjects set status = 'handed_to_syndic', syndic_visible_at = now() where id = $1",
    )
    .bind(b.subject)
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "insert into syndic_handoffs (community_id, subject_id, request_text, handed_by_membership_id)
         values ($1, $2, 'Faire réviser l''ascenseur.', $3)",
    )
    .bind(b.community.id)
    .bind(b.subject)
    .bind(b.carol)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let page = public_page(&db, token).await;
    assert!(
        page.body.contains("Faire réviser l&#39;ascenseur."),
        "{}",
        page.body
    );
    assert!(
        !page.body.contains("Devis de 4 000"),
        "never the Syndic thread"
    );
}

#[sqlx::test]
async fn an_abandoned_subject_shows_its_status_but_not_the_reason(db: PgPool) {
    let b = building(&db).await;
    let token = b.enabled(&db).await;
    sqlx::query(
        "update subjects set status = 'abandoned', abandon_reason = 'Mme Martin a déménagé.',
                closed_at = now()
         where id = $1",
    )
    .bind(b.subject)
    .execute(&db)
    .await
    .unwrap();

    let page = public_page(&db, token).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("Abandonné"));
    assert!(!page.body.contains("déménagé"));
}

#[sqlx::test]
async fn a_signed_in_member_goes_to_the_full_page(db: PgPool) {
    let b = building(&db).await;
    let token = b.enabled(&db).await;
    let cookie = sign_in(&db, b.dan).await;
    let reply = get(&app(&db), "demo", &format!("/p/{token}"), Some(&cookie)).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(
        reply.location.as_deref(),
        Some(format!("/subjects/{}", b.subject).as_str())
    );
}

#[sqlx::test]
async fn a_link_works_only_on_its_own_community(db: PgPool) {
    let b = building(&db).await;
    let token = b.enabled(&db).await;
    support::community(&db, "autre").await;
    let elsewhere = get(&app(&db), "autre", &format!("/p/{token}"), None).await;
    assert_eq!(elsewhere.status, StatusCode::NOT_FOUND);
    let unknown = public_page(
        &db,
        Uuid::from_u128(0x0123_4567_89ab_4cde_8f01_2345_6789_abcd),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    let malformed = get(&app(&db), "demo", "/p/not-a-uuid", None).await;
    assert_eq!(malformed.status, StatusCode::NOT_FOUND);
}
