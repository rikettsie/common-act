//! The community's settings, edited by the CS.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::Router;
use axum::http::StatusCode;
use serde_json::Value;
use sqlx::PgPool;
use support::web::{Reply, app, get, post_form, sign_in};
use uuid::Uuid;

struct Building {
    community: support::Community,
    app: Router,
    cs_cookie: String,
}

async fn building(db: &PgPool) -> Building {
    let community = support::community(db, "demo").await;
    let cs: Uuid = support::owner(db, community.id, "cs@example.test").await;
    support::cs_mandate(db, &community, cs).await.unwrap();
    let cs_cookie = sign_in(db, cs).await;
    Building {
        community,
        app: app(db),
        cs_cookie,
    }
}

impl Building {
    async fn save(&self, name: &str, address: &str, welcome: &str, firm: &str) -> Reply {
        post_form(
            &self.app,
            "demo",
            "/settings/identity",
            &self.cs_cookie,
            &[
                ("name", name),
                ("address", address),
                ("welcome_text", welcome),
                ("syndic_name", firm),
            ],
        )
        .await
    }
}

async fn events(db: &PgPool) -> Vec<Value> {
    sqlx::query_scalar(
        "select data from community_events where kind = 'setting_changed' order by id",
    )
    .fetch_all(db)
    .await
    .unwrap()
}

#[sqlx::test]
async fn changes_are_saved_and_each_recorded_with_old_and_new_values(db: PgPool) {
    let building = building(&db).await;
    let reply = building
        .save(
            "Résidence Démo",
            "1 rue de la Paix",
            "Bienvenue.\r\n\r\nAG le 3 juin.",
            "Cabinet Gestion",
        )
        .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    let (name, welcome, firm): (String, String, String) =
        sqlx::query_as("select name, welcome_text, syndic_name from communities where id = $1")
            .bind(building.community.id)
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(name, "Résidence Démo");
    assert_eq!(welcome, "Bienvenue.\n\nAG le 3 juin.");
    assert_eq!(firm, "Cabinet Gestion");

    let recorded = events(&db).await;
    let fields: Vec<&str> = recorded
        .iter()
        .map(|data| data["field"].as_str().unwrap())
        .collect();
    assert_eq!(fields, ["name", "address", "welcome_text", "syndic_name"]);
    assert_eq!(recorded[0]["old"], "demo");
    assert_eq!(recorded[0]["new"], "Résidence Démo");
}

#[sqlx::test]
async fn the_syndic_firm_address_is_saved_and_recorded(db: PgPool) {
    let building = building(&db).await;
    let reply = post_form(
        &building.app,
        "demo",
        "/settings/identity",
        &building.cs_cookie,
        &[
            ("name", "demo"),
            ("address", ""),
            ("welcome_text", ""),
            ("syndic_name", "Cabinet Gestion"),
            ("syndic_address", " 5 avenue du Siège, 75008 Paris "),
        ],
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    let address: String =
        sqlx::query_scalar("select syndic_address from communities where id = $1")
            .bind(building.community.id)
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(address, "5 avenue du Siège, 75008 Paris");
    let fields: Vec<String> = events(&db)
        .await
        .iter()
        .map(|data| data["field"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(fields, ["syndic_name", "syndic_address"]);
    let page = get(
        &building.app,
        "demo",
        "/settings",
        Some(&building.cs_cookie),
    )
    .await;
    assert!(
        page.body
            .contains("value=\"5 avenue du Siège, 75008 Paris\"")
    );
}

#[sqlx::test]
async fn saving_unchanged_values_records_nothing(db: PgPool) {
    let building = building(&db).await;
    building.save("Résidence Démo", "", "", "").await;
    let before = events(&db).await.len();
    let reply = building.save(" Résidence Démo ", "", "", "").await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(events(&db).await.len(), before);
}

#[sqlx::test]
async fn empty_name_or_too_long_values_are_refused(db: PgPool) {
    let building = building(&db).await;
    let long_address = "a".repeat(301);
    let reply = building.save(" ", &long_address, "", "").await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        reply
            .body
            .contains("Le nom de la copropriété est obligatoire.")
    );
    assert!(reply.body.contains("Adresse : 300 caractères au plus."));
    assert!(events(&db).await.is_empty());
}

/// The identity form, as `<form …>` up to its closing tag.
fn identity_form(body: &str) -> &str {
    let start = body
        .find("<form method=\"post\" action=\"/settings/identity\"")
        .unwrap();
    &body[start..start + body[start..].find("</form>").unwrap()]
}

#[sqlx::test]
async fn the_settings_form_waits_for_a_change_before_saving(db: PgPool) {
    let building = building(&db).await;
    let page = get(
        &building.app,
        "demo",
        "/settings",
        Some(&building.cs_cookie),
    )
    .await;
    let form = identity_form(&page.body);
    assert!(form.contains("data-track-changes"), "{form}");
    assert!(!form.contains("data-unsaved"), "{form}");
}

#[sqlx::test]
async fn a_refused_save_keeps_the_settings_form_ready_to_save(db: PgPool) {
    let building = building(&db).await;
    let reply = building.save(" ", "", "", "").await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    let form = identity_form(&reply.body);
    assert!(form.contains("data-track-changes data-unsaved"), "{form}");
}

#[sqlx::test]
async fn welcome_text_appears_on_the_home_page_as_escaped_paragraphs(db: PgPool) {
    let building = building(&db).await;
    building
        .save("demo", "", "Bienvenue <b>à tous</b>.\n\nAG le 3 juin.", "")
        .await;
    let home = get(&building.app, "demo", "/", None).await;
    assert!(!home.body.contains("<b>"), "HTML is escaped");
    assert!(
        home.body
            .contains("<p>Bienvenue &#60;b&#62;à tous&#60;/b&#62;.</p>"),
        "{}",
        home.body
    );
    assert!(home.body.contains("<p>AG le 3 juin.</p>"));
}

#[sqlx::test]
async fn home_page_links_the_cs_pages_for_the_cs_only(db: PgPool) {
    let building = building(&db).await;
    let cs_home = get(&building.app, "demo", "/", Some(&building.cs_cookie)).await;
    assert!(cs_home.body.contains("href=\"/settings\""));
    assert!(cs_home.body.contains("href=\"/lots\""));
    let owner = support::owner(&db, building.community.id, "owner@example.test").await;
    let owner_cookie = sign_in(&db, owner).await;
    let owner_home = get(&building.app, "demo", "/", Some(&owner_cookie)).await;
    assert!(!owner_home.body.contains("href=\"/settings\""));
}

#[sqlx::test]
async fn only_the_cs_reaches_the_settings(db: PgPool) {
    let building = building(&db).await;
    assert_eq!(
        get(
            &building.app,
            "demo",
            "/settings",
            Some(&building.cs_cookie)
        )
        .await
        .status,
        StatusCode::OK
    );
    let owner = support::owner(&db, building.community.id, "owner@example.test").await;
    let cookie = sign_in(&db, owner).await;
    assert_eq!(
        get(&building.app, "demo", "/settings", Some(&cookie))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    let reply = post_form(
        &building.app,
        "demo",
        "/settings/identity",
        &cookie,
        &[
            ("name", "Pirate"),
            ("address", ""),
            ("welcome_text", ""),
            ("syndic_name", ""),
        ],
    )
    .await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert_eq!(
        get(&building.app, "demo", "/settings", None).await.status,
        StatusCode::SEE_OTHER
    );
}

mod syndic_contacts {
    use super::*;

    async fn add(building: &Building, first: &str, last: &str, email: &str) -> Reply {
        post_form(
            &building.app,
            "demo",
            "/settings/syndic-contacts",
            &building.cs_cookie,
            &[("first_name", first), ("last_name", last), ("email", email)],
        )
        .await
    }

    async fn contact(db: &PgPool) -> (Uuid, String, bool) {
        sqlx::query_as(
            "select m.id, m.status::text, m.digest_enabled from memberships m
             where m.role = 'syndic'",
        )
        .fetch_one(db)
        .await
        .unwrap()
    }

    #[sqlx::test]
    async fn added_contact_is_listed_and_receives_nothing(db: PgPool) {
        let building = building(&db).await;
        let reply = add(&building, "Service", "Copropriété", "gestion@cabinet.test").await;
        assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
        let (id, status, digest) = contact(&db).await;
        assert_eq!((status.as_str(), digest), ("listed", false));
        let jobs: i64 = sqlx::query_scalar("select count(*) from jobs")
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(jobs, 0);
        let data: Value =
            sqlx::query_scalar("select data from community_events where kind = 'syndic_changed'")
                .fetch_one(&db)
                .await
                .unwrap();
        assert_eq!(data["action"], "contact_added");
        assert_eq!(data["membership_id"], id.to_string());
        assert!(!data.to_string().contains("cabinet.test"));

        let page = get(
            &building.app,
            "demo",
            "/settings",
            Some(&building.cs_cookie),
        )
        .await;
        assert!(
            page.body
                .contains("Service Copropriété (gestion@cabinet.test)")
        );
    }

    #[sqlx::test]
    async fn a_member_address_cannot_be_a_syndic_contact(db: PgPool) {
        let building = building(&db).await;
        let reply = add(&building, "Paul", "Membre", "cs@example.test").await;
        assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(reply.body.contains("un membre de la copropriété"));
    }

    #[sqlx::test]
    async fn a_removed_contact_can_be_added_again(db: PgPool) {
        let building = building(&db).await;
        add(&building, "Service", "Copropriété", "gestion@cabinet.test").await;
        let (id, _, _) = contact(&db).await;
        let removed = post_form(
            &building.app,
            "demo",
            &format!("/settings/syndic-contacts/{id}/remove"),
            &building.cs_cookie,
            &[],
        )
        .await;
        assert_eq!(removed.status, StatusCode::SEE_OTHER);
        assert_eq!(contact(&db).await.1, "removed");
        add(&building, "Service", "Copropriété", "gestion@cabinet.test").await;
        assert_eq!(contact(&db).await, (id, "listed".to_owned(), false));
    }

    #[sqlx::test]
    async fn invalid_contact_lists_every_problem(db: PgPool) {
        let building = building(&db).await;
        let reply = add(&building, "", "", "pas-une-adresse").await;
        assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
        for message in [
            "Prénom manquant.",
            "Nom manquant.",
            "Adresse e-mail invalide",
        ] {
            assert!(reply.body.contains(message), "{message} missing");
        }
    }

    async fn add_detailed(building: &Building, job_title: &str, description: &str) -> Reply {
        post_form(
            &building.app,
            "demo",
            "/settings/syndic-contacts",
            &building.cs_cookie,
            &[
                ("first_name", "Gilles"),
                ("last_name", "Gestion"),
                ("email", "gilles@cabinet.test"),
                ("job_title", job_title),
                ("description", description),
            ],
        )
        .await
    }

    async fn details(db: &PgPool) -> (Option<String>, Option<String>) {
        sqlx::query_as(
            "select contact_job_title, contact_description from memberships where role = 'syndic'",
        )
        .fetch_one(db)
        .await
        .unwrap()
    }

    #[sqlx::test]
    async fn a_contact_can_have_a_job_title_and_a_description(db: PgPool) {
        let building = building(&db).await;
        let reply = add_detailed(
            &building,
            " Gestionnaire de copropriété ",
            "À contacter pour les travaux",
        )
        .await;
        assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
        assert_eq!(
            details(&db).await,
            (
                Some("Gestionnaire de copropriété".to_owned()),
                Some("À contacter pour les travaux".to_owned())
            )
        );
        let page = get(
            &building.app,
            "demo",
            "/settings",
            Some(&building.cs_cookie),
        )
        .await;
        assert!(
            page.body
                .contains("Gilles Gestion, Gestionnaire de copropriété (gilles@cabinet.test)")
        );
        assert!(page.body.contains("À contacter pour les travaux"));
    }

    async fn add_with_phones(building: &Building, phones: &str) -> Reply {
        post_form(
            &building.app,
            "demo",
            "/settings/syndic-contacts",
            &building.cs_cookie,
            &[
                ("first_name", "Gilles"),
                ("last_name", "Gestion"),
                ("email", "gilles@cabinet.test"),
                ("phone_numbers", phones),
            ],
        )
        .await
    }

    async fn phone_numbers(db: &PgPool) -> Option<Vec<String>> {
        sqlx::query_scalar("select contact_phone_numbers from memberships where role = 'syndic'")
            .fetch_one(db)
            .await
            .unwrap()
    }

    #[sqlx::test]
    async fn a_contact_can_have_several_phone_numbers(db: PgPool) {
        let building = building(&db).await;
        let reply = add_with_phones(&building, " 01 23 45 67 89\r\n\r\n+33 6 12 34 56 78 ").await;
        assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
        assert_eq!(
            phone_numbers(&db).await,
            Some(vec![
                "01 23 45 67 89".to_owned(),
                "+33 6 12 34 56 78".to_owned()
            ])
        );
        let page = get(
            &building.app,
            "demo",
            "/settings",
            Some(&building.cs_cookie),
        )
        .await;
        assert!(
            page.body
                .contains("<a href=\"tel:0123456789\">01 23 45 67 89</a>"),
            "{}",
            page.body
        );
        assert!(
            page.body
                .contains("<a href=\"tel:+33612345678\">+33 6 12 34 56 78</a>")
        );
    }

    #[sqlx::test]
    async fn phone_numbers_are_optional(db: PgPool) {
        let building = building(&db).await;
        add_with_phones(&building, "  ").await;
        assert_eq!(phone_numbers(&db).await, None);
    }

    #[sqlx::test]
    async fn an_invalid_phone_number_is_refused(db: PgPool) {
        let building = building(&db).await;
        let reply = add_with_phones(&building, "01 23 45 67 89\nappelez-moi").await;
        assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(
            reply
                .body
                .contains("Numéro de téléphone invalide « appelez-moi »."),
            "{}",
            reply.body
        );
        assert_eq!(
            sqlx::query_scalar::<_, i64>("select count(*) from memberships where role = 'syndic'")
                .fetch_one(&db)
                .await
                .unwrap(),
            0
        );
    }

    #[sqlx::test]
    async fn both_details_are_optional(db: PgPool) {
        let building = building(&db).await;
        add_detailed(&building, "", " ").await;
        assert_eq!(details(&db).await, (None, None));
    }

    #[sqlx::test]
    async fn editing_details_is_recorded_without_values(db: PgPool) {
        let building = building(&db).await;
        add_detailed(&building, "Comptable", "").await;
        let (id, _, _) = contact(&db).await;
        let edit = |job_title: &'static str, description: &'static str| {
            let app = building.app.clone();
            let cookie = building.cs_cookie.clone();
            async move {
                post_form(
                    &app,
                    "demo",
                    &format!("/settings/syndic-contacts/{id}"),
                    &cookie,
                    &[("job_title", job_title), ("description", description)],
                )
                .await
            }
        };
        assert_eq!(
            edit("Gestionnaire", "Travaux").await.status,
            StatusCode::SEE_OTHER
        );
        assert_eq!(
            details(&db).await,
            (Some("Gestionnaire".to_owned()), Some("Travaux".to_owned()))
        );
        edit("Gestionnaire", "Travaux").await;
        let updates: Vec<Value> = sqlx::query_scalar(
            "select data from community_events where data->>'action' = 'contact_updated'",
        )
        .fetch_all(&db)
        .await
        .unwrap();
        assert_eq!(updates.len(), 1, "an unchanged edit records nothing");
        assert!(!updates[0].to_string().contains("Gestionnaire"));

        let history = get(&building.app, "demo", "/history", Some(&building.cs_cookie)).await;
        assert!(
            history
                .body
                .contains("Contact du Syndic modifié : Gilles Gestion")
        );
    }

    #[sqlx::test]
    async fn too_long_details_are_refused(db: PgPool) {
        let building = building(&db).await;
        let long_title = "a".repeat(101);
        let reply = add_detailed(&building, &long_title, "").await;
        assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(reply.body.contains("Fonction : 100 caractères au plus."));
    }
}
