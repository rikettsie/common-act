//! The compiled binary's commands, run as real processes: configuration from
//! the environment, logging, database connection and signal handling.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

use std::net::{SocketAddr, TcpListener};
use std::process::{Child, Command, ExitStatus, Output};
use std::time::{Duration, Instant};

use sqlx::PgPool;

const BINARY: &str = env!("CARGO_BIN_EXE_common-act");

/// The connection string of the per-test database `db` was opened on.
fn database_url_for(db: &PgPool) -> String {
    let base = std::env::var("DATABASE_URL").expect("DATABASE_URL is set for tests");
    let (server, _) = base
        .rsplit_once('/')
        .expect("DATABASE_URL ends with a database name");
    let name = db
        .connect_options()
        .get_database()
        .expect("per-test database has a name")
        .to_owned();
    format!("{server}/{name}")
}

/// A command for the binary with an empty environment, except the variable
/// coverage tools use to collect profiles from child processes.
fn binary() -> Command {
    let mut command = Command::new(BINARY);
    command.env_clear();
    if let Ok(profile) = std::env::var("LLVM_PROFILE_FILE") {
        command.env("LLVM_PROFILE_FILE", profile);
    }
    command
}

fn run(args: &[&str], envs: &[(&str, &str)]) -> Output {
    binary()
        .args(args)
        .envs(envs.iter().copied())
        .output()
        .expect("run the binary")
}

fn free_local_address() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap()
}

fn wait_for_exit(child: &mut Child, timeout: Duration) -> Option<ExitStatus> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Some(status) = child.try_wait().unwrap() {
            return Some(status);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    None
}

#[test]
fn unknown_command_fails_and_shows_the_usage() {
    let output = run(
        &["frobnicate"],
        &[("DATABASE_URL", "postgres://unused/none")],
    );
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Usage: common-act"));
}

#[test]
fn help_lists_the_commands() {
    let output = run(&["--help"], &[]);
    assert!(output.status.success());
    let help = String::from_utf8_lossy(&output.stdout);
    for command in ["serve", "migrate", "healthcheck", "send-test-email"] {
        assert!(help.contains(command), "{command} missing from:\n{help}");
    }
}

#[test]
fn missing_database_url_is_reported_by_name() {
    let output = run(&["serve"], &[]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("DATABASE_URL"));
}

#[test]
fn healthcheck_command_fails_when_nothing_listens() {
    let addr = free_local_address().to_string();
    let output = run(
        &["healthcheck"],
        &[
            ("DATABASE_URL", "postgres://unused/none"),
            ("BIND_ADDR", &addr),
        ],
    );
    assert!(!output.status.success());
}

#[sqlx::test(migrations = false)]
async fn migrate_command_creates_the_schema(db: PgPool) {
    let url = database_url_for(&db);
    let output = tokio::task::spawn_blocking(move || run(&["migrate"], &[("DATABASE_URL", &url)]))
        .await
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let subjects_table: i64 = sqlx::query_scalar(
        "select count(*) from information_schema.tables where table_name = 'subjects'",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(subjects_table, 1);
}

#[sqlx::test]
async fn server_stops_cleanly_on_sigterm(db: PgPool) {
    let url = database_url_for(&db);
    let addr = free_local_address();
    let status = tokio::task::spawn_blocking(move || {
        // Production log format, so the JSON logging path runs too.
        let mut server = binary()
            .arg("serve")
            .env("LOG_FORMAT", "json")
            .env("DATABASE_URL", &url)
            .env("BIND_ADDR", addr.to_string())
            .spawn()
            .expect("start the server");

        let deadline = Instant::now() + Duration::from_secs(10);
        while common_act::healthcheck::check(addr).is_err() {
            assert!(Instant::now() < deadline, "server never became healthy");
            std::thread::sleep(Duration::from_millis(100));
        }

        let killed = Command::new("kill")
            .args(["-TERM", &server.id().to_string()])
            .status()
            .expect("send SIGTERM");
        assert!(killed.success());
        wait_for_exit(&mut server, Duration::from_secs(10))
    })
    .await
    .unwrap();

    let status = status.expect("server did not stop within 10 seconds");
    assert!(status.success(), "exit status: {status}");
}

#[test]
fn send_test_email_requires_an_address() {
    let output = run(
        &["send-test-email"],
        &[("DATABASE_URL", "postgres://unused/none")],
    );
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("<ADDRESS>"));
}

#[test]
fn send_test_email_rejects_a_malformed_address() {
    let output = run(
        &["send-test-email", "not-an-address"],
        &[("DATABASE_URL", "postgres://unused/none")],
    );
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("is not an email address"));
}

#[sqlx::test]
async fn admin_commands_open_a_community_end_to_end(db: PgPool) {
    let url = database_url_for(&db);
    let outputs = tokio::task::spawn_blocking(move || {
        let env = [
            ("DATABASE_URL", url.as_str()),
            ("BASE_DOMAIN", "commonact.test"),
        ];
        let grant = run(
            &[
                "admin",
                "grant",
                "root@example.org",
                "--first-name",
                "Root",
                "--last-name",
                "Admin",
            ],
            &env,
        );
        let community = [
            "admin",
            "create-community",
            "--name",
            "Résidence Les Tilleuls",
            "--address",
            "12 rue des Tilleuls",
            "--city",
            "Paris",
            "--postcode",
            "75018",
            "--cs-email",
            "president@example.org",
            "--cs-first-name",
            "Paul",
            "--cs-last-name",
            "Président",
            "--cs-ag-date",
            "2026-06-12",
            "--as",
            "root@example.org",
        ];
        let preview = run(&community, &env);
        let created = run(&[&community[..], &["--yes"]].concat(), &env);
        (grant, preview, created)
    })
    .await
    .unwrap();
    let (grant, preview, created) = outputs;

    assert!(
        grant.status.success(),
        "{}",
        String::from_utf8_lossy(&grant.stderr)
    );
    assert!(preview.status.success());
    assert!(String::from_utf8_lossy(&preview.stdout).contains("Preview only"));
    assert!(
        created.status.success(),
        "{}",
        String::from_utf8_lossy(&created.stderr)
    );
    assert!(String::from_utf8_lossy(&created.stdout).contains("https://tilleuls.commonact.test"));

    let communities: i64 = sqlx::query_scalar("select count(*) from communities")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(communities, 1, "the preview must not have created anything");
}

#[test]
fn malformed_general_assembly_date_is_rejected_by_the_command_line() {
    let output = run(
        &[
            "admin",
            "create-community",
            "--name",
            "X",
            "--address",
            "Y",
            "--city",
            "Z",
            "--postcode",
            "00000",
            "--cs-email",
            "a@example.org",
            "--cs-first-name",
            "A",
            "--cs-last-name",
            "B",
            "--cs-ag-date",
            "12/06/2026",
            "--as",
            "root@example.org",
        ],
        &[("DATABASE_URL", "postgres://unused/none")],
    );
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("YYYY-MM-DD"));
}
