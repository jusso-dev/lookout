//! Postgres integration harness: one throwaway database per test.
//!
//! Set `TEST_DATABASE_URL` (or `DATABASE_URL`) to a server where the user may
//! create databases. Each [`TestDb`] creates `lookout_test_<random>`, applies
//! migrations and drops the database (forcefully) when it goes out of scope,
//! so tests run in parallel without sharing state.
//!
//! Without a URL the tests print a skip message and pass, except under CI
//! (`CI` set), where a missing database is an error.

use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{ConnectOptions, Connection, Executor, PgPool};
use std::str::FromStr;

pub struct TestDb {
    pub pool: PgPool,
    pub url: String,
    admin: PgConnectOptions,
    name: String,
}

/// Get a fresh migrated database, or return from the test if none is set up.
#[macro_export]
macro_rules! test_db {
    () => {
        match $crate::support::db::TestDb::new().await {
            Some(db) => db,
            None => return,
        }
    };
}

fn server_url() -> Option<String> {
    std::env::var("TEST_DATABASE_URL")
        .or_else(|_| std::env::var("DATABASE_URL"))
        .ok()
        .filter(|s| !s.is_empty())
}

impl TestDb {
    pub async fn new() -> Option<Self> {
        let db = Self::unmigrated().await?;
        lookout::db::migrate(&db.pool)
            .await
            .expect("apply migrations");
        Some(db)
    }

    /// A fresh migrated database initialised with C collation (`LC_COLLATE = 'C'`,
    /// `LC_CTYPE = 'C'`), for testing locale-sensitive SQL such as `lower()`.
    #[allow(dead_code)]
    pub async fn new_c_locale() -> Option<Self> {
        let db = Self::create_with_clause(
            "TEMPLATE template0 ENCODING 'UTF8' LC_COLLATE 'C' LC_CTYPE 'C'",
        )
        .await?;
        lookout::db::migrate(&db.pool)
            .await
            .expect("apply migrations");
        Some(db)
    }

    /// A fresh database with no migrations applied.
    pub async fn unmigrated() -> Option<Self> {
        Self::create_with_clause("").await
    }

    async fn create_with_clause(clause: &str) -> Option<Self> {
        let Some(url) = server_url() else {
            if std::env::var_os("CI").is_some() {
                panic!("DATABASE_URL or TEST_DATABASE_URL must be set in CI");
            }
            eprintln!("skipping database test: set TEST_DATABASE_URL or DATABASE_URL to run it");
            return None;
        };
        let admin = PgConnectOptions::from_str(&url).expect("valid database URL");
        let name = format!("lookout_test_{}", uuid::Uuid::new_v4().simple());
        let mut conn = admin
            .connect()
            .await
            .expect("connect to test Postgres server");
        let ddl = if clause.is_empty() {
            format!("CREATE DATABASE {name}")
        } else {
            format!("CREATE DATABASE {name} {clause}")
        };
        conn.execute(sqlx::AssertSqlSafe(ddl))
            .await
            .expect("create test database");
        conn.close().await.ok();

        let options = admin.clone().database(&name);
        let pool = PgPoolOptions::new()
            .max_connections(10)
            .connect_with(options)
            .await
            .expect("connect to test database");
        let mut test_url = url::Url::parse(&url).expect("valid database URL");
        test_url.set_path(&name);
        Some(Self {
            pool,
            url: test_url.to_string(),
            admin,
            name,
        })
    }
}

impl Drop for TestDb {
    fn drop(&mut self) {
        let admin = self.admin.clone();
        let name = self.name.clone();
        // Drop cannot await. Use a private runtime on its own thread; the
        // pool's connections are closed server-side by `WITH (FORCE)`.
        let _ = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async move {
                if let Ok(mut conn) = admin.connect().await {
                    let _ = conn
                        .execute(sqlx::AssertSqlSafe(format!(
                            "DROP DATABASE IF EXISTS {name} WITH (FORCE)"
                        )))
                        .await;
                    let _ = conn.close().await;
                }
            });
        })
        .join();
    }
}
