//! Platform administration commands, through the library API.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

use common_act::admin::{self, AdminError, GrantOutcome, PersonName, RevokeOutcome};
use lettre::Address;
use sqlx::PgPool;

fn address(email: &str) -> Address {
    email.parse().unwrap()
}

fn name() -> Option<PersonName> {
    Some(PersonName {
        first_name: "Alice".to_owned(),
        last_name: "Démo".to_owned(),
    })
}

async fn admin_count(db: &PgPool) -> i64 {
    sqlx::query_scalar("select count(*) from platform_admins")
        .fetch_one(db)
        .await
        .unwrap()
}

#[sqlx::test]
async fn grant_creates_the_account_and_the_admin_right(db: PgPool) {
    let outcome = admin::grant(&db, &address("alice@example.org"), name().as_ref())
        .await
        .unwrap();
    assert_eq!(outcome, GrantOutcome::Granted);
    assert_eq!(admin_count(&db).await, 1);
}

#[sqlx::test]
async fn grant_without_names_needs_an_existing_account(db: PgPool) {
    let result = admin::grant(&db, &address("nobody@example.org"), None).await;
    assert!(matches!(result, Err(AdminError::NamesRequired)));
    assert_eq!(admin_count(&db).await, 0);
}

#[sqlx::test]
async fn granting_twice_changes_nothing(db: PgPool) {
    let alice = address("alice@example.org");
    admin::grant(&db, &alice, name().as_ref()).await.unwrap();
    let again = admin::grant(&db, &address("ALICE@example.org"), None)
        .await
        .unwrap();
    assert_eq!(again, GrantOutcome::AlreadyAdmin);
    assert_eq!(admin_count(&db).await, 1);
}

#[sqlx::test]
async fn the_last_admin_cannot_be_revoked(db: PgPool) {
    let alice = address("alice@example.org");
    admin::grant(&db, &alice, name().as_ref()).await.unwrap();
    assert!(matches!(
        admin::revoke(&db, &alice).await,
        Err(AdminError::LastAdmin)
    ));
    assert_eq!(admin_count(&db).await, 1);
}

#[sqlx::test]
async fn an_admin_can_be_revoked_while_another_remains(db: PgPool) {
    let alice = address("alice@example.org");
    let bob = address("bob@example.org");
    admin::grant(&db, &alice, name().as_ref()).await.unwrap();
    admin::grant(&db, &bob, name().as_ref()).await.unwrap();

    assert_eq!(
        admin::revoke(&db, &bob).await.unwrap(),
        RevokeOutcome::Revoked
    );
    assert_eq!(
        admin::revoke(&db, &bob).await.unwrap(),
        RevokeOutcome::WasNotAdmin
    );
    assert_eq!(admin_count(&db).await, 1);
}

mod subdomains {
    use super::*;
    use common_act::admin::subdomain::{Location, pick_subdomain};

    fn paris() -> Location {
        Location {
            city: "Paris".to_owned(),
            postcode: "75018".to_owned(),
        }
    }

    async fn take(db: &PgPool, subdomain: &str) {
        let admin: uuid::Uuid = sqlx::query_scalar(
            "insert into users (email, first_name, last_name)
             values ($1 || '@example.org', 'A', 'B') returning id",
        )
        .bind(subdomain)
        .fetch_one(db)
        .await
        .unwrap();
        sqlx::query("insert into communities (name, subdomain, created_by) values ($1, $1, $2)")
            .bind(subdomain)
            .bind(admin)
            .execute(db)
            .await
            .unwrap();
    }

    async fn pick(db: &PgPool, name: &str, imposed: Option<&str>) -> Result<String, AdminError> {
        let mut conn = db.acquire().await.unwrap();
        pick_subdomain(&mut conn, name, &paris(), imposed)
            .await
            .map(|subdomain| subdomain.as_str().to_owned())
    }

    #[sqlx::test]
    async fn free_suggestion_is_used(db: PgPool) {
        assert_eq!(
            pick(&db, "Résidence Les Tilleuls", None).await.unwrap(),
            "tilleuls"
        );
    }

    #[sqlx::test]
    async fn taken_suggestion_falls_back_to_the_city(db: PgPool) {
        take(&db, "tilleuls").await;
        assert_eq!(
            pick(&db, "Résidence Les Tilleuls", None).await.unwrap(),
            "tilleuls-paris"
        );
    }

    #[sqlx::test]
    async fn taken_city_variant_falls_back_to_the_postcode(db: PgPool) {
        take(&db, "tilleuls").await;
        take(&db, "tilleuls-paris").await;
        assert_eq!(
            pick(&db, "Résidence Les Tilleuls", None).await.unwrap(),
            "tilleuls-paris-75018"
        );
    }

    #[sqlx::test]
    async fn reserved_suggestion_counts_as_taken(db: PgPool) {
        assert_eq!(
            pick(&db, "Résidence Admin", None).await.unwrap(),
            "admin-paris"
        );
    }

    #[sqlx::test]
    async fn every_candidate_taken_is_an_error(db: PgPool) {
        for subdomain in ["tilleuls", "tilleuls-paris", "tilleuls-paris-75018"] {
            take(&db, subdomain).await;
        }
        let error = pick(&db, "Résidence Les Tilleuls", None).await.unwrap_err();
        assert!(error.to_string().contains("--subdomain"), "{error}");
    }

    #[sqlx::test]
    async fn imposed_subdomain_is_normalized(db: PgPool) {
        assert_eq!(
            pick(&db, "Peu importe", Some("Les Tilleuls"))
                .await
                .unwrap(),
            "les-tilleuls"
        );
    }

    #[sqlx::test]
    async fn taken_imposed_subdomain_is_an_error(db: PgPool) {
        take(&db, "tilleuls").await;
        assert!(pick(&db, "Peu importe", Some("tilleuls")).await.is_err());
    }
}

mod communities {
    use super::*;
    use common_act::admin::community::{
        CreationOutcome, FirstCsMember, NewCommunity, create_community,
    };
    use common_act::admin::subdomain::Location;
    use time::{Date, Month};

    const ADMIN: &str = "admin@example.org";

    fn today() -> Date {
        Date::from_calendar_date(2026, Month::December, 20).unwrap()
    }

    async fn platform_admin(db: &PgPool) {
        admin::grant(db, &address(ADMIN), name().as_ref())
            .await
            .unwrap();
    }

    fn input() -> NewCommunity {
        NewCommunity {
            name: "Résidence Les Tilleuls".to_owned(),
            street: "12 rue des Tilleuls".to_owned(),
            location: Location {
                city: "Paris".to_owned(),
                postcode: "75018".to_owned(),
            },
            subdomain: None,
            first_cs_member: FirstCsMember {
                email: address("president@example.org"),
                name: PersonName {
                    first_name: "Paul".to_owned(),
                    last_name: "Président".to_owned(),
                },
                ag_date: Date::from_calendar_date(2026, Month::June, 12).unwrap(),
            },
            acting_admin: address(ADMIN),
        }
    }

    async fn count(db: &PgPool, table: &str) -> i64 {
        let sql = match table {
            "communities" => "select count(*) from communities",
            "users" => "select count(*) from users",
            "tantieme_keys" => "select count(*) from tantieme_keys",
            "community_events" => "select count(*) from community_events",
            other => panic!("no count query for {other}"),
        };
        sqlx::query_scalar(sql).fetch_one(db).await.unwrap()
    }

    #[sqlx::test]
    async fn preview_writes_nothing(db: PgPool) {
        platform_admin(&db).await;
        let outcome = create_community(&db, &input(), today(), false)
            .await
            .unwrap();
        let CreationOutcome::Preview(plan) = outcome else {
            panic!("expected a preview");
        };
        assert_eq!(plan.subdomain.as_str(), "tilleuls");
        assert_eq!(plan.address, "12 rue des Tilleuls, 75018 Paris");
        assert_eq!(count(&db, "communities").await, 0);
        assert_eq!(count(&db, "users").await, 1, "only the admin exists");
    }

    #[sqlx::test]
    async fn applying_creates_the_community_key_member_mandate_and_history(db: PgPool) {
        platform_admin(&db).await;
        let outcome = create_community(&db, &input(), today(), true)
            .await
            .unwrap();
        let CreationOutcome::Created(created) = outcome else {
            panic!("expected a creation");
        };

        let (role, status, ag_date): (String, String, Date) = sqlx::query_as(
            "select m.role::text, m.status::text, c.ag_date
             from memberships m join cs_mandates c on c.membership_id = m.id
             where m.id = $1",
        )
        .bind(created.cs_membership)
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!((role.as_str(), status.as_str()), ("owner", "active"));
        assert_eq!(
            ag_date,
            Date::from_calendar_date(2026, Month::June, 12).unwrap()
        );

        let general_keys: i64 = sqlx::query_scalar(
            "select count(*) from tantieme_keys where community_id = $1 and code = 'general'",
        )
        .bind(created.community)
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!(general_keys, 1);

        let events: Vec<String> = sqlx::query_scalar(
            "select kind from community_events where community_id = $1 order by id",
        )
        .bind(created.community)
        .fetch_all(&db)
        .await
        .unwrap();
        assert_eq!(
            events,
            vec!["created", "member_joined", "cs_mandate_started"]
        );
    }

    #[sqlx::test]
    async fn existing_account_is_reused_for_the_first_cs_member(db: PgPool) {
        platform_admin(&db).await;
        let mut input = input();
        input.first_cs_member.email = address(ADMIN);
        create_community(&db, &input, today(), true).await.unwrap();
        assert_eq!(count(&db, "users").await, 1);
    }

    #[sqlx::test]
    async fn acting_person_must_be_a_platform_admin(db: PgPool) {
        let result = create_community(&db, &input(), today(), true).await;
        assert!(matches!(result, Err(AdminError::NotPlatformAdmin(_))));
        assert_eq!(count(&db, "communities").await, 0);
    }

    #[sqlx::test]
    async fn future_general_assembly_date_is_refused(db: PgPool) {
        platform_admin(&db).await;
        let mut input = input();
        input.first_cs_member.ag_date =
            Date::from_calendar_date(2026, Month::December, 21).unwrap();
        let result = create_community(&db, &input, today(), true).await;
        assert!(matches!(result, Err(AdminError::InvalidInput(_))));
    }

    #[sqlx::test]
    async fn failure_midway_leaves_no_trace(db: PgPool) {
        platform_admin(&db).await;
        // A first-name check failing in the database aborts after the community insert.
        let mut input = input();
        input.first_cs_member.name.first_name = "   ".to_owned();
        assert!(create_community(&db, &input, today(), true).await.is_err());
        assert_eq!(count(&db, "communities").await, 0);
        assert_eq!(count(&db, "tantieme_keys").await, 0);
        assert_eq!(count(&db, "community_events").await, 0);
    }
}

mod data_controller {
    use super::*;
    use common_act::admin::data_controller::{DataController, set_data_controller};

    const ADMIN: &str = "admin@example.org";

    async fn community(db: &PgPool) {
        admin::grant(db, &address(ADMIN), name().as_ref())
            .await
            .unwrap();
        sqlx::query(
            "insert into communities (name, subdomain, created_by)
             select 'Résidence Démo', 'demo', user_id from platform_admins",
        )
        .execute(db)
        .await
        .unwrap();
    }

    fn controller(name: &str) -> DataController {
        DataController {
            name: name.to_owned(),
            email: address("president@example.org"),
        }
    }

    #[sqlx::test]
    async fn data_controller_is_stored_and_its_change_recorded_without_values(db: PgPool) {
        community(&db).await;
        set_data_controller(
            &db,
            "demo",
            &controller(" Paul Président "),
            &address(ADMIN),
        )
        .await
        .unwrap();
        let (name, email): (String, String) = sqlx::query_as(
            "select data_controller_name, data_controller_email::text from communities",
        )
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!(
            (name.as_str(), email.as_str()),
            ("Paul Président", "president@example.org")
        );
        let data: serde_json::Value =
            sqlx::query_scalar("select data from community_events where kind = 'setting_changed'")
                .fetch_one(&db)
                .await
                .unwrap();
        assert_eq!(data, serde_json::json!({ "field": "data_controller" }));
    }

    #[sqlx::test]
    async fn unknown_community_is_an_error(db: PgPool) {
        community(&db).await;
        let result =
            set_data_controller(&db, "nowhere", &controller("Paul"), &address(ADMIN)).await;
        assert!(matches!(result, Err(AdminError::InvalidInput(_))));
    }

    #[sqlx::test]
    async fn only_a_platform_admin_can_set_it(db: PgPool) {
        community(&db).await;
        let result = set_data_controller(
            &db,
            "demo",
            &controller("Paul"),
            &address("someone@example.org"),
        )
        .await;
        assert!(matches!(result, Err(AdminError::NotPlatformAdmin(_))));
    }

    #[sqlx::test]
    async fn blank_name_is_refused(db: PgPool) {
        community(&db).await;
        let result = set_data_controller(&db, "demo", &controller("  "), &address(ADMIN)).await;
        assert!(matches!(result, Err(AdminError::InvalidInput(_))));
    }
}
