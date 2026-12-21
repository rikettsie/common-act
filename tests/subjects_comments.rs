//! A subject's discussion: reading and adding comments.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::Router;
use axum::http::StatusCode;
use sqlx::PgPool;
use support::web::{Reply, app, get, post_form, sign_in};
use uuid::Uuid;

struct Building {
    app: Router,
    author: Uuid,
    neighbour: Uuid,
    cs: Uuid,
    open: Uuid,
    pending: Uuid,
}

async fn building(db: &PgPool) -> Building {
    let community = support::community(db, "demo").await;
    let author = support::owner(db, community.id, "author@example.test").await;
    let neighbour = support::owner(db, community.id, "neighbour@example.test").await;
    sqlx::query("update users set first_name = 'Nina', last_name = 'Voisin' where email = 'neighbour@example.test'")
        .execute(db)
        .await
        .unwrap();
    let cs = support::owner(db, community.id, "cs@example.test").await;
    support::cs_mandate(db, &community, cs).await.unwrap();
    let open = support::public_subject(db, community.id, author, "Interphone", 3, true).await;
    let pending = support::public_subject(db, community.id, author, "Vélos", 1, false).await;
    Building {
        app: app(db),
        author,
        neighbour,
        cs,
        open,
        pending,
    }
}

impl Building {
    async fn comment(&self, db: &PgPool, who: Uuid, subject: Uuid, body: &str) -> Reply {
        let cookie = sign_in(db, who).await;
        post_form(
            &self.app,
            "demo",
            &format!("/subjects/{subject}/comments"),
            &cookie,
            &[("body", body)],
        )
        .await
    }

    async fn page(&self, db: &PgPool, who: Uuid, subject: Uuid) -> String {
        let cookie = sign_in(db, who).await;
        get(
            &self.app,
            "demo",
            &format!("/subjects/{subject}"),
            Some(&cookie),
        )
        .await
        .body
    }
}

async fn count(db: &PgPool) -> i64 {
    sqlx::query_scalar("select count(*) from comments")
        .fetch_one(db)
        .await
        .unwrap()
}

#[sqlx::test]
async fn a_member_comments_an_open_subject_and_lands_on_the_comment(db: PgPool) {
    let building = building(&db).await;
    let reply = building
        .comment(
            &db,
            building.neighbour,
            building.open,
            "Bonne idée.\r\n\r\nJe suis pour.",
        )
        .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    let id: Uuid = sqlx::query_scalar("select id from comments")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(
        reply.location,
        Some(format!("/subjects/{}#comment-{id}", building.open))
    );
    let page = building.page(&db, building.author, building.open).await;
    assert!(page.contains(&format!("id=\"comment-{id}\"")));
    assert!(page.contains("<strong>Nina Voisin</strong>"));
    assert!(page.contains("<p>Bonne idée.</p><p>Je suis pour.</p>"));
}

#[sqlx::test]
async fn comments_are_shown_oldest_first(db: PgPool) {
    let building = building(&db).await;
    building
        .comment(&db, building.neighbour, building.open, "Avis numéro un")
        .await;
    building
        .comment(&db, building.author, building.open, "Avis numéro deux")
        .await;
    let page = building.page(&db, building.cs, building.open).await;
    assert!(page.find("Avis numéro un").unwrap() < page.find("Avis numéro deux").unwrap());
}

#[sqlx::test]
async fn a_pending_subject_is_discussed_by_its_author_and_the_cs_only(db: PgPool) {
    let building = building(&db).await;
    assert_eq!(
        building
            .comment(&db, building.cs, building.pending, "Pouvez-vous préciser ?")
            .await
            .status,
        StatusCode::SEE_OTHER
    );
    assert_eq!(
        building
            .comment(&db, building.author, building.pending, "Oui.")
            .await
            .status,
        StatusCode::SEE_OTHER
    );
    assert_eq!(
        building
            .comment(&db, building.neighbour, building.pending, "Moi aussi")
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(count(&db).await, 2);
}

#[sqlx::test]
async fn a_withdrawn_subject_can_still_be_commented(db: PgPool) {
    let building = building(&db).await;
    sqlx::query("update subjects set status = 'withdrawn', closed_at = now() where id = $1")
        .bind(building.pending)
        .execute(&db)
        .await
        .unwrap();
    let reply = building
        .comment(&db, building.author, building.pending, "Je le reprendrai.")
        .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
}

#[sqlx::test]
async fn an_empty_comment_is_refused_and_a_long_one_too(db: PgPool) {
    let building = building(&db).await;
    let empty = building
        .comment(&db, building.neighbour, building.open, "   ")
        .await;
    assert_eq!(empty.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(empty.body.contains("Le commentaire est vide."));
    let long = "a".repeat(10_001);
    let too_long = building
        .comment(&db, building.neighbour, building.open, &long)
        .await;
    assert_eq!(too_long.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(too_long.body.contains(&long), "the draft is kept");
    assert_eq!(count(&db).await, 0);
}

#[sqlx::test]
async fn html_in_a_comment_is_shown_as_text(db: PgPool) {
    let building = building(&db).await;
    building
        .comment(
            &db,
            building.neighbour,
            building.open,
            "<script>alert(1)</script>",
        )
        .await;
    let page = building.page(&db, building.author, building.open).await;
    assert!(!page.contains("<script>alert(1)</script>"));
    assert!(page.contains("&#60;script&#62;alert(1)&#60;/script&#62;"));
}

mod own_comments {
    use super::*;

    async fn posted(building: &Building, db: &PgPool) -> Uuid {
        building
            .comment(db, building.neighbour, building.open, "Je suis pour.")
            .await;
        sqlx::query_scalar("select id from comments")
            .fetch_one(db)
            .await
            .unwrap()
    }

    async fn act(
        building: &Building,
        db: &PgPool,
        who: Uuid,
        comment: Uuid,
        action: &str,
        body: Option<&str>,
    ) -> Reply {
        let cookie = sign_in(db, who).await;
        let path = format!("/subjects/{}/comments/{comment}/{action}", building.open);
        let form: Vec<(&str, &str)> = body.map(|body| vec![("body", body)]).unwrap_or_default();
        post_form(&building.app, "demo", &path, &cookie, &form).await
    }

    #[sqlx::test]
    async fn the_author_edits_their_comment_and_it_says_so(db: PgPool) {
        let building = building(&db).await;
        let comment = posted(&building, &db).await;
        let page = building.page(&db, building.neighbour, building.open).await;
        assert!(
            page.contains(&format!("/comments/{comment}/edit")),
            "offered to the author"
        );
        let reply = act(
            &building,
            &db,
            building.neighbour,
            comment,
            "edit",
            Some("Je suis contre, finalement."),
        )
        .await;
        assert_eq!(reply.status, StatusCode::SEE_OTHER);
        let page = building.page(&db, building.author, building.open).await;
        assert!(page.contains("Je suis contre, finalement."));
        assert!(page.contains("modifié le "));
        assert!(
            !page.contains(&format!("/comments/{comment}/edit")),
            "not offered to others"
        );
    }

    #[sqlx::test]
    async fn no_one_else_edits_or_deletes_it(db: PgPool) {
        let building = building(&db).await;
        let comment = posted(&building, &db).await;
        let edit = act(
            &building,
            &db,
            building.author,
            comment,
            "edit",
            Some("Piraté"),
        )
        .await;
        assert_eq!(edit.status, StatusCode::FORBIDDEN);
        let delete = act(&building, &db, building.cs, comment, "delete", None).await;
        assert_eq!(delete.status, StatusCode::FORBIDDEN);
        let body: String = sqlx::query_scalar("select body from comments")
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(body, "Je suis pour.");
    }

    #[sqlx::test]
    async fn a_deleted_comment_keeps_its_row_but_not_its_text(db: PgPool) {
        let building = building(&db).await;
        let comment = posted(&building, &db).await;
        let reply = act(&building, &db, building.neighbour, comment, "delete", None).await;
        assert_eq!(reply.status, StatusCode::SEE_OTHER);
        let page = building.page(&db, building.author, building.open).await;
        assert!(page.contains("Commentaire supprimé par son auteur."));
        assert!(!page.contains("Je suis pour."));
        assert_eq!(count(&db).await, 1, "the row stays");
        let again = act(
            &building,
            &db,
            building.neighbour,
            comment,
            "edit",
            Some("Retour"),
        )
        .await;
        assert_eq!(
            again.status,
            StatusCode::NOT_FOUND,
            "a deleted comment cannot be edited"
        );
    }

    #[sqlx::test]
    async fn an_empty_edit_is_refused(db: PgPool) {
        let building = building(&db).await;
        let comment = posted(&building, &db).await;
        let reply = act(
            &building,
            &db,
            building.neighbour,
            comment,
            "edit",
            Some(" "),
        )
        .await;
        assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(reply.body.contains("Le commentaire est vide."));
    }
}

mod moderation {
    use super::*;

    async fn hide(
        building: &Building,
        db: &PgPool,
        who: Uuid,
        comment: Uuid,
        reason: &str,
    ) -> Reply {
        let cookie = sign_in(db, who).await;
        post_form(
            &building.app,
            "demo",
            &format!("/subjects/{}/comments/{comment}/hide", building.open),
            &cookie,
            &[("reason", reason)],
        )
        .await
    }

    async fn posted(building: &Building, db: &PgPool) -> Uuid {
        building
            .comment(db, building.neighbour, building.open, "Propos déplacé.")
            .await;
        sqlx::query_scalar("select id from comments")
            .fetch_one(db)
            .await
            .unwrap()
    }

    #[sqlx::test]
    async fn the_cs_hides_a_comment_and_its_reason_shows_instead(db: PgPool) {
        let building = building(&db).await;
        let comment = posted(&building, &db).await;
        let page = building.page(&db, building.cs, building.open).await;
        assert!(page.contains("Masquer ce commentaire"));
        let reply = hide(
            &building,
            &db,
            building.cs,
            comment,
            "Propos personnel envers un voisin",
        )
        .await;
        assert_eq!(reply.status, StatusCode::SEE_OTHER);
        let page = building.page(&db, building.neighbour, building.open).await;
        assert!(
            page.contains("Masqué par le conseil syndical : Propos personnel envers un voisin")
        );
        assert!(!page.contains("Propos déplacé."));
        let (kind, reason): (String, String) = sqlx::query_as(
            "select kind, data->>'reason' from subject_events where kind = 'comment_hidden'",
        )
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!(
            (kind.as_str(), reason.as_str()),
            ("comment_hidden", "Propos personnel envers un voisin")
        );
    }

    #[sqlx::test]
    async fn a_reason_is_required(db: PgPool) {
        let building = building(&db).await;
        let comment = posted(&building, &db).await;
        let reply = hide(&building, &db, building.cs, comment, "  ").await;
        assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(
            reply
                .body
                .contains("Indiquez pourquoi ce commentaire est masqué")
        );
        let hidden: bool = sqlx::query_scalar("select hidden_at is not null from comments")
            .fetch_one(&db)
            .await
            .unwrap();
        assert!(!hidden);
    }

    #[sqlx::test]
    async fn only_the_cs_hides_and_never_its_own_comment(db: PgPool) {
        let building = building(&db).await;
        let comment = posted(&building, &db).await;
        let page = building.page(&db, building.author, building.open).await;
        assert!(!page.contains("Masquer ce commentaire"));
        assert_eq!(
            hide(&building, &db, building.author, comment, "Je n'aime pas")
                .await
                .status,
            StatusCode::FORBIDDEN
        );
        building
            .comment(&db, building.cs, building.open, "Avis du CS")
            .await;
        let own: Uuid = sqlx::query_scalar("select id from comments where body = 'Avis du CS'")
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(
            hide(&building, &db, building.cs, own, "Erreur")
                .await
                .status,
            StatusCode::FORBIDDEN
        );
    }

    #[sqlx::test]
    async fn a_hidden_comment_can_no_longer_be_edited_by_its_author(db: PgPool) {
        let building = building(&db).await;
        let comment = posted(&building, &db).await;
        hide(&building, &db, building.cs, comment, "Hors sujet").await;
        let cookie = sign_in(&db, building.neighbour).await;
        let reply = post_form(
            &building.app,
            "demo",
            &format!("/subjects/{}/comments/{comment}/edit", building.open),
            &cookie,
            &[("body", "Contournement")],
        )
        .await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND);
    }
}

mod syndic_response {
    use super::*;

    async fn record(building: &Building, db: &PgPool, who: Uuid, date: &str, body: &str) -> Reply {
        let cookie = sign_in(db, who).await;
        post_form(
            &building.app,
            "demo",
            &format!("/subjects/{}/syndic-response", building.open),
            &cookie,
            &[("received_on", date), ("body", body)],
        )
        .await
    }

    #[sqlx::test]
    async fn a_cs_member_records_the_syndic_s_answer(db: PgPool) {
        let building = building(&db).await;
        let reply = record(
            &building,
            &db,
            building.cs,
            "2026-12-18",
            "Un devis est demandé à l'entreprise.",
        )
        .await;
        assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
        let kind: String = sqlx::query_scalar("select kind::text from comments")
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(kind, "syndic_response");
        let page = building.page(&db, building.neighbour, building.open).await;
        assert!(page.contains("Réponse du Syndic</span> <span>du 18/12/2026, transmise par"));
        assert!(page.contains("Un devis est demandé"));
        let events: i64 = sqlx::query_scalar(
            "select count(*) from subject_events where kind = 'syndic_response_recorded'",
        )
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!(events, 1);
    }

    #[sqlx::test]
    async fn only_the_cs_records_it(db: PgPool) {
        let building = building(&db).await;
        let page = building.page(&db, building.neighbour, building.open).await;
        assert!(!page.contains("Enregistrer une réponse du Syndic"));
        let reply = record(&building, &db, building.neighbour, "2026-12-18", "Faux").await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN);
        assert_eq!(count(&db).await, 0);
    }

    #[sqlx::test]
    async fn a_date_and_a_text_are_required(db: PgPool) {
        let building = building(&db).await;
        let reply = record(&building, &db, building.cs, "", " ").await;
        assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(reply.body.contains("Le commentaire est vide."));
        assert!(
            reply
                .body
                .contains("Indiquez la date de la réponse du Syndic.")
        );
        let future = record(&building, &db, building.cs, "2999-01-01", "Texte").await;
        assert!(future.body.contains("ne peut pas être dans le futur"));
        assert_eq!(count(&db).await, 0);
    }
}

#[sqlx::test]
async fn the_discussion_updates_in_place_with_htmx(db: PgPool) {
    let building = building(&db).await;
    building
        .comment(&db, building.neighbour, building.open, "Avis")
        .await;
    let page = building.page(&db, building.neighbour, building.open).await;
    assert!(page.contains("id=\"discussion\""));
    assert!(page.contains("hx-boost=\"true\" hx-target=\"#discussion\" hx-select=\"#discussion\""));
    assert!(
        page.contains("hx-select=\"#edit-comment-form\""),
        "edit in place"
    );
}
