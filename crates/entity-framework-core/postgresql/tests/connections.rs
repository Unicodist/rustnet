//! Opening connections, signing in, encryption, the pool, and what happens
//! when a connection is lost.

mod common;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use common::{TempDatabase, server};
use rustnet_entity_framework_core::*;
use rustnet_entity_framework_core_postgresql::*;
use rustnet_entity_framework_core_relational::storage::{BatchKind, DbBatch, DbCommand, DbConnection};
use rustnet_system::{DateTime, DateTimeKind, DateTimeOffset, Exception, ExceptionKind, Result};
use rustnet_threading::{CancellationToken, CancellationTokenSource};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[derive(Debug, Entity, Default)]
struct Blog {
    blog_id: i32,
    url: String,
}

#[derive(DbContext)]
struct Db {
    context: DbContext,
    blogs: DbSet<Blog>,
}

type Settings = NpgsqlConnectionStringBuilder;

/// What the server says about a connection that these settings open.
#[derive(Debug, Entity, Default)]
struct Session {
    #[key]
    pid: i32,
    is_encrypted: bool,
    user_name: String,
    application: String,
    zone: String,
    path: String,
    timeout: String,
}

#[derive(DbContext)]
struct Sessions {
    context: DbContext,
    session: DbSet<Session>,
}

const SESSION: &str = "CREATE VIEW session AS SELECT pg_backend_pid() AS pid, (SELECT ssl FROM pg_stat_ssl WHERE pid = \
                       pg_backend_pid()) AS is_encrypted, session_user::text AS user_name, \
                       current_setting('application_name') AS application, current_setting('TimeZone') AS zone, \
                       current_setting('search_path') AS path, current_setting('lock_timeout') AS timeout; \
                       GRANT SELECT ON session TO PUBLIC";

async fn session(settings: &Settings) -> Result<Session> {
    let db = Sessions::new(DbContextOptionsBuilder::new().use_npgsql(settings.to_string()).options())?;
    db.session.as_no_tracking().single_async().await
}

/// A database with the view, and the certificates of `start-server.sh`.
async fn with_certificates() -> Option<(TempDatabase, PathBuf)> {
    let Some(directory) = std::env::var_os("RUSTNET_TEST_POSTGRES_CERTIFICATES") else {
        eprintln!("Skipped, because RUSTNET_TEST_POSTGRES_CERTIFICATES isn't set.");
        return None;
    };
    let database = TempDatabase::create().await?;
    database.execute(SESSION).await;
    Some((database, directory.into()))
}

fn messages(error: &Exception) -> String {
    let inner = error.inner_exception().map(messages).unwrap_or_default();
    format!("{}: {inner}", error.message())
}

#[tokio::test]
async fn settings_of_the_session() -> Result<()> {
    let Some(database) = TempDatabase::create().await else { return Ok(()) };
    database.execute(SESSION).await;
    let mut settings = database.settings();
    settings.application_name = Some("my app".into());
    settings.timezone = Some("Asia/Kathmandu".into());
    settings.search_path = Some("public,x".into());
    settings.options = Some("-c lock_timeout=1234".into());
    let session = session(&settings).await?;
    assert_eq!(
        [session.application, session.zone, session.path, session.timeout],
        ["my app", "Asia/Kathmandu", "public,x", "1234ms"]
    );
    Ok(())
}

#[tokio::test]
async fn ssl_modes() -> Result<()> {
    let Some((database, certificates)) = with_certificates().await else { return Ok(()) };
    let open = |mode, host: &str, root: Option<&str>| {
        let mut settings = database.settings();
        settings.ssl_mode = mode;
        settings.host = host.into();
        settings.root_certificate = root.map(|name| certificates.join(name));
        async move { session(&settings).await.map(|s| s.is_encrypted) }
    };
    use SslMode::*;
    for (mode, is_encrypted) in [(Disable, false), (Allow, false), (Prefer, true), (Require, true)] {
        assert_eq!(open(mode, "127.0.0.1", None).await?, is_encrypted, "{mode:?}");
    }
    let refused = |result: Result<bool>, reason: &str| {
        let text = messages(&result.unwrap_err());
        assert!(text.contains("SSL handshake") && text.contains(reason), "{text}");
    };
    for mode in [Require, VerifyCA, VerifyFull] {
        assert!(open(mode, "localhost", Some("ca.pem")).await?);
        refused(open(mode, "localhost", Some("other.pem")).await, "UnknownIssuer");
        // Somebody who trusts exactly this certificate.
        refused(open(mode, "localhost", Some("client.pem")).await, "UnknownIssuer");
    }
    assert!(open(VerifyCA, "127.0.0.1", Some("ca.pem")).await?);
    refused(open(VerifyFull, "127.0.0.1", Some("ca.pem")).await, "not valid for");
    // The operating system doesn't know the authority.
    refused(open(VerifyFull, "localhost", None).await, "UnknownIssuer");
    let error = open(VerifyFull, "localhost", Some("no-such-file")).await.unwrap_err();
    assert!(error.message().contains("no-such-file"), "{error}");
    Ok(())
}

#[tokio::test]
async fn ways_to_sign_in() -> Result<()> {
    let Some((database, certificates)) = with_certificates().await else { return Ok(()) };
    let open = |user: &str, change: &dyn Fn(&mut Settings)| {
        let mut settings = database.settings();
        settings.username = Some(user.into());
        settings.password = Some("secret".into());
        change(&mut settings);
        async move { session(&settings).await }
    };
    for user in ["with_md5", "with_cleartext", "only_encrypted", "only_plain", "without_rights"] {
        let session = open(user, &|_| {}).await?;
        assert_eq!(session.user_name, user);
        assert_eq!(session.is_encrypted, user != "only_plain");
        for password in ["wrong", ""] {
            let error = open(user, &|s| s.password = Some(password.into())).await.unwrap_err();
            let states =
                [PostgresErrorCodes::INVALID_PASSWORD, PostgresErrorCodes::INVALID_AUTHORIZATION_SPECIFICATION];
            match error.sql_state() {
                Some(state) => assert!(states.contains(&state), "{error}"),
                None => assert!(error.message().contains("No password has been provided"), "{error}"),
            }
        }
    }
    // `Allow` tries without encryption first.
    assert!(open("only_encrypted", &|s| s.ssl_mode = SslMode::Allow).await?.is_encrypted);
    for (user, mode) in [("only_encrypted", SslMode::Disable), ("only_plain", SslMode::Require)] {
        let error = open(user, &|s| s.ssl_mode = mode).await.unwrap_err();
        assert_eq!(error.sql_state(), Some(PostgresErrorCodes::INVALID_AUTHORIZATION_SPECIFICATION));
    }

    let with_certificate = |s: &mut Settings| {
        s.password = None;
        s.ssl_certificate = Some(certificates.join("client.pem"));
        s.ssl_key = Some(certificates.join("client.key"));
    };
    assert_eq!(open("with_certificate", &with_certificate).await?.user_name, "with_certificate");
    assert!(open("with_certificate", &|_| {}).await.is_err());

    // Channel binding needs encryption and SCRAM.
    let require = |s: &mut Settings| s.channel_binding = ChannelBinding::Require;
    assert!(open("only_encrypted", &require).await?.is_encrypted);
    open("only_encrypted", &|s| s.channel_binding = ChannelBinding::Disable).await?;
    let without_encryption = |s: &mut Settings| {
        require(s);
        s.ssl_mode = SslMode::Disable;
    };
    for (user, change) in [
        ("with_md5", &require as &dyn Fn(&mut Settings)),
        ("with_cleartext", &require),
        ("without_rights", &without_encryption),
    ] {
        let error = open(user, change).await.unwrap_err();
        assert!(error.message().contains("Channel binding is required"), "{error}");
    }
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn unix_domain_sockets() -> Result<()> {
    let Some((database, certificates)) = with_certificates().await else { return Ok(()) };
    let mut settings = database.settings();
    settings.host = certificates.parent().unwrap().to_str().unwrap().into();
    if !std::path::Path::new(&format!("{}/.s.PGSQL.{}", settings.host, settings.port)).exists() {
        eprintln!("Skipped, because the server runs in a container.");
        return Ok(());
    }
    assert!(!session(&settings).await?.is_encrypted);
    Ok(())
}

#[tokio::test]
async fn connections_that_can_not_be_opened() -> Result<()> {
    let open = |text: String| async move { NpgsqlConnection::new(&text)?.open_async().await };
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let start = Instant::now();
    // Nobody accepts it.
    let error = open(format!("Host=127.0.0.1;Port={port};Username=u;Timeout=1")).await.unwrap_err();
    assert!(error.inner_exception().unwrap().is(&ExceptionKind::TimeoutException), "{error:?}");
    assert!(error.is_transient() && start.elapsed() < Duration::from_secs(5));

    // Another kind of server.
    for answer in ["HTTP/1.1 400 Bad Request\r\n\r\n", "R\x7f\x7f\x7f\x7f", ""] {
        for mode in ["Disable", "Require"] {
            let server = async {
                let (mut stream, _) = listener.accept().await.unwrap();
                let _ = stream.read(&mut [0; 1024]).await;
                let _ = stream.write_all(answer.as_bytes()).await;
            };
            // The first one is of the attempt that timed out.
            let server = async {
                if answer.starts_with("HTTP") && mode == "Disable" {
                    let _ = listener.accept().await;
                }
                server.await;
            };
            let (error, ()) = tokio::join!(
                open(format!("Host=127.0.0.1;Port={port};Username=u;Password=p;Timeout=5;SSL Mode={mode}")),
                server
            );
            assert!(!error.unwrap_err().is(&ExceptionKind::TimeoutException));
        }
    }
    drop(listener);
    let error = open(format!("Host=127.0.0.1;Port={port};Username=u")).await.unwrap_err();
    assert_eq!(error.message(), format!("Failed to connect to 127.0.0.1:{port}"));
    assert!(error.is_transient());

    let Some(server) = server() else { return Ok(()) };
    let error = open(format!("{server};Database=no_such_database")).await.unwrap_err();
    assert_eq!(error.sql_state(), Some(PostgresErrorCodes::INVALID_CATALOG_NAME));
    Ok(())
}

async fn create(change: impl FnOnce(&mut Settings)) -> Result<Option<(TempDatabase, DbContextOptions<Db>)>> {
    let Some(database) = TempDatabase::new() else { return Ok(None) };
    Db::new(database.options())?.database().ensure_created_async().await?;
    let mut settings = database.settings();
    // Not the pool of `database.options()`.
    settings.application_name = Some("tested".into());
    change(&mut settings);
    let options = DbContextOptionsBuilder::new().use_npgsql(settings.to_string()).options();
    Ok(Some((database, options)))
}

async fn pids(database: &TempDatabase) -> Vec<i32> {
    let sql = "SELECT pid FROM pg_stat_activity WHERE datname = current_database() AND application_name = 'tested' \
               ORDER BY pid";
    database.raw().await.query(sql, &[]).await.unwrap().iter().map(|row| row.get(0)).collect()
}

/// Waits for the server, which doesn't end its processes at once.
async fn wait_for_pids(database: &TempDatabase, is_expected: impl Fn(&[i32]) -> bool) {
    let start = Instant::now();
    while !is_expected(&pids(database).await) {
        assert!(start.elapsed() < Duration::from_secs(10), "{:?}", pids(database).await);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn the_pool_keeps_connections_until_it_is_cleared() -> Result<()> {
    let Some((database, options)) = create(|_| {}).await? else { return Ok(()) };
    for _ in 0..5 {
        Db::new(options.clone())?.blogs.count_async().await?;
    }
    let first = pids(&database).await;
    assert_eq!(first.len(), 1);
    let mut settings = database.settings();
    settings.application_name = Some("tested".into());
    let connection = NpgsqlConnection::new(&settings.to_string())?;
    connection.open_async().await?;
    assert_eq!(pids(&database).await, first);
    NpgsqlConnection::clear_pool(&connection);
    assert_eq!(pids(&database).await, first, "it is used");
    connection.close();
    wait_for_pids(&database, <[i32]>::is_empty).await;
    Ok(())
}

#[tokio::test]
async fn without_a_pool() -> Result<()> {
    let Some((database, options)) = create(|s| s.pooling = false).await? else { return Ok(()) };
    let db = Db::new(options)?;
    db.blogs.count_async().await?;
    wait_for_pids(&database, <[i32]>::is_empty).await;
    let transaction = db.database().begin_transaction_async().await?;
    db.blogs.count_async().await?;
    assert_eq!(pids(&database).await.len(), 1);
    drop(transaction);
    wait_for_pids(&database, <[i32]>::is_empty).await;
    Ok(())
}

#[tokio::test]
async fn a_pool_has_a_largest_size() -> Result<()> {
    let change = |s: &mut Settings| {
        s.max_pool_size = 1;
        s.timeout = 1;
    };
    let Some((_database, options)) = create(change).await? else { return Ok(()) };
    let (first, second) = (Db::new(options.clone())?, Db::new(options)?);
    let transaction = first.database().begin_transaction_async().await?;
    let error = second.blogs.count_async().await.unwrap_err();
    assert_eq!(
        error.message(),
        "The connection pool has been exhausted, either raise 'Max Pool Size' (currently 1) or 'Timeout' (currently 1 \
         seconds) in your connection string."
    );
    let source = CancellationTokenSource::new();
    source.cancel_after(Duration::from_millis(20))?;
    let error = second.blogs.to_list_async_with_token(&source.token()).await.unwrap_err();
    assert!(error.is(&ExceptionKind::OperationCanceledException));
    let (count, ()) = tokio::join!(second.blogs.count_async(), async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        drop(transaction);
    });
    assert_eq!(count?, 0);
    Ok(())
}

#[tokio::test]
async fn connections_that_nobody_uses_are_closed() -> Result<()> {
    let change = |s: &mut Settings| {
        s.connection_idle_lifetime = 1;
        s.min_pool_size = 1;
    };
    let Some((database, options)) = create(change).await? else { return Ok(()) };
    let contexts = (0..3).map(|_| Db::new(options.clone())).collect::<Result<Vec<_>>>()?;
    let mut transactions = Vec::new();
    for db in &contexts {
        transactions.push(db.database().begin_transaction_async().await?);
        db.blogs.count_async().await?;
    }
    assert_eq!(pids(&database).await.len(), 3);
    drop(transactions);
    wait_for_pids(&database, |pids| pids.len() == 1).await;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert_eq!(pids(&database).await.len(), 1);
    Ok(())
}

#[tokio::test]
async fn old_connections_are_replaced() -> Result<()> {
    let Some((database, options)) = create(|s| s.connection_lifetime = 1).await? else { return Ok(()) };
    let db = Db::new(options)?;
    db.blogs.count_async().await?;
    let first = pids(&database).await;
    tokio::time::sleep(Duration::from_millis(1100)).await;
    db.blogs.count_async().await?;
    wait_for_pids(&database, |pids| pids.len() < 2 && pids != first).await;
    Ok(())
}

const KILL: &str = "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE application_name = 'tested' AND datname = \
                    current_database()";

#[tokio::test]
async fn lost_connections() -> Result<()> {
    let Some((database, options)) = create(|_| {}).await? else { return Ok(()) };
    let db = Db::new(options.clone())?;
    db.blogs.count_async().await?;
    // Before the pool can notice it.
    database.execute(KILL).await;
    assert!(db.database().can_connect_async().await?);
    // The pool notices it.
    database.execute(KILL).await;
    wait_for_pids(&database, <[i32]>::is_empty).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(db.blogs.count_async().await?, 0);

    let transaction = db.database().begin_transaction_async().await?;
    db.blogs.add(Blog::default())?;
    db.save_changes_async().await?;
    database.execute(KILL).await;
    let error = db.blogs.count_async().await.unwrap_err();
    assert_eq!(error.sql_state(), Some(PostgresErrorCodes::ADMIN_SHUTDOWN), "{error:?}");
    assert!(error.is_transient());
    assert!(transaction.commit_async().await.is_err());
    transaction.rollback_async().await?;
    drop(transaction);
    db.change_tracker().clear();
    db.blogs.add(Blog::default())?;
    db.save_changes_async().await?;
    assert_eq!(db.blogs.count_async().await?, 1);
    Ok(())
}

/// A context that keeps its connection open gets a new one, but not in the
/// middle of a transaction.
#[tokio::test]
async fn an_open_connection_that_is_lost_is_replaced() -> Result<()> {
    let Some((database, options)) = create(|_| {}).await? else { return Ok(()) };
    let db = Db::new(options)?;
    db.database().open_connection_async().await?;
    for ends_with_commit in [true, false] {
        database.execute(KILL).await;
        wait_for_pids(&database, <[i32]>::is_empty).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(db.database().can_connect_async().await?);
        assert_eq!(db.blogs.count_async().await?, 0);
        // A transaction before it doesn't matter.
        let transaction = db.database().begin_transaction_async().await?;
        db.blogs.count_async().await?;
        if ends_with_commit { transaction.commit_async().await? } else { transaction.rollback_async().await? }
    }
    let transaction = db.database().begin_transaction_async().await?;
    db.blogs.count_async().await?;
    database.execute(KILL).await;
    for _ in 0..2 {
        assert!(db.blogs.count_async().await.is_err());
    }
    drop(transaction);
    assert_eq!(db.blogs.count_async().await?, 0);
    Ok(())
}

/// A connection belongs to the runtime that opened it.
#[test]
fn every_runtime_has_its_own_connections() {
    let Some(server) = server() else { return };
    let text = format!("{server};Database=postgres;Application Name=runtimes");
    let runtime = || tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let connection = NpgsqlConnection::new(&text).unwrap();
    for _ in 0..3 {
        runtime().block_on(async {
            let other = NpgsqlConnection::new(&text).unwrap();
            other.open_async().await.unwrap();
            other.close();
            connection.open_async().await.unwrap();
        });
        // Its runtime has ended.
        assert!(!connection.is_open());
    }
}

#[tokio::test]
async fn statements_that_are_kept_prepared() -> Result<()> {
    let Some((database, _)) = create(|_| {}).await? else { return Ok(()) };
    let mut settings = database.settings();
    settings.max_auto_prepare = 2;
    settings.auto_prepare_min_usages = 2;
    database
        .execute("CREATE VIEW prepared AS SELECT row_number() OVER ()::int AS blog_id, statement AS url FROM pg_prepared_statements")
        .await;
    let connection = NpgsqlConnection::new(&settings.to_string())?;
    connection.open_async().await?;
    #[derive(DbContext)]
    struct Prepared {
        context: DbContext,
        prepared: DbSet<Blog>,
    }
    let prepared = || async {
        let options = DbContextOptionsBuilder::new().use_npgsql_connection(&connection).options();
        let db = Prepared::new(options)?;
        let all = db.prepared.as_no_tracking().to_array_async().await?;
        Ok::<_, Exception>(all.iter().map(|b| b.url.clone()).filter(|t| !t.contains("prepared")).collect::<Vec<_>>())
    };
    let options = DbContextOptionsBuilder::new().use_npgsql_connection(&connection).options();
    let db = Db::new(options)?;
    for i in 0..10 {
        db.blogs.add(Blog { url: i.to_string(), ..Default::default() })?;
        db.save_changes_async().await?;
        assert_eq!(db.blogs.as_no_tracking().where_(|b| b.url.eq(i.to_string())).count_async().await?, 1);
        assert_eq!(db.blogs.find_async(i + 1).await?.unwrap().read().url, i.to_string());
        db.blogs.as_no_tracking().order_by(|b| b.url).to_array_async().await?;
        assert!(prepared().await?.len() <= 2);
    }

    // Others change the table, so the statements don't fit any more.
    let db = Db::new(DbContextOptionsBuilder::new().use_npgsql_connection(&connection).options())?;
    let all = db.blogs.as_no_tracking().order_by(|b| b.blog_id);
    for _ in 0..3 {
        assert_eq!(all.to_array_async().await?.len(), 10);
    }
    assert!(prepared().await?.iter().any(|t| t.contains("ORDER BY")));
    database.execute("ALTER TABLE blogs ALTER url TYPE varchar(50)").await;
    assert_eq!(all.to_array_async().await?.len(), 10);
    // A pooler can give us another connection, which doesn't have them.
    for _ in 0..3 {
        all.to_array_async().await?;
    }
    let batch = DbBatch {
        commands: vec![DbCommand::new("DEALLOCATE ALL;")],
        kind: BatchKind::Update,
        transaction: None,
        timeout: Duration::from_secs(5),
    };
    assert!(connection.execute(batch.into(), &CancellationToken::none()).await.error.is_none());
    assert_eq!(all.to_array_async().await?.len(), 10);
    Ok(())
}

/// The server leaves out everything after a statement that fails, also the end
/// of a statement that isn't kept any more.
#[tokio::test]
async fn failed_saves_do_not_leave_statements_prepared() -> Result<()> {
    #[derive(Debug, Entity, Default)]
    struct Statement {
        #[key]
        name: String,
    }
    #[derive(DbContext)]
    struct Statements {
        context: DbContext,
        blogs: DbSet<Blog>,
        statements: DbSet<Statement>,
    }
    let Some((database, _)) = create(|_| {}).await? else { return Ok(()) };
    database.execute("CREATE VIEW statements AS SELECT name FROM pg_prepared_statements").await;
    let mut settings = database.settings();
    settings.max_auto_prepare = 2;
    settings.auto_prepare_min_usages = 1;
    let connection = NpgsqlConnection::new(&settings.to_string())?;
    connection.open_async().await?;
    let context =
        || Statements::new(DbContextOptionsBuilder::new().use_npgsql_connection(&connection).options()).unwrap();
    let db = context();
    db.blogs.add(Blog { blog_id: 1000, ..Default::default() })?;
    db.save_changes_async().await?;
    for i in 0..10 {
        let db = context();
        // The first statement of the save fails.
        db.blogs.remove(Blog { blog_id: 5000 + i, ..Default::default() })?;
        db.blogs.add(Blog { blog_id: 1000, ..Default::default() })?;
        db.blogs.add(Blog::default())?;
        assert!(db.save_changes_async().await.is_err());
        context().blogs.where_(|b| b.blog_id.eq(i)).take(i as usize + 1).load_async().await?;
        context().blogs.order_by(|b| b.url).load_async().await?;
        let kept = context().statements.as_no_tracking().to_array_async().await?.len();
        assert!(kept <= 2, "{kept}");
    }
    Ok(())
}

/// A certificate that has expired can be replaced while the application runs.
#[tokio::test]
async fn certificates_are_read_again() -> Result<()> {
    let Some((database, certificates)) = with_certificates().await else { return Ok(()) };
    let file = std::env::temp_dir().join(format!("{}.pem", database.name));
    let write = |name: &str| {
        let read = |extension: &str| std::fs::read(certificates.join(format!("{name}.{extension}"))).unwrap();
        std::fs::write(&file, [read("pem"), read("key")].concat()).unwrap();
    };
    let mut settings = database.settings();
    settings.username = Some("with_certificate".into());
    settings.password = None;
    settings.ssl_certificate = Some(file.clone());
    write("other");
    assert!(session(&settings).await.is_err());
    write("client");
    assert_eq!(session(&settings).await?.user_name, "with_certificate");
    // Also one that still works, once the pool is cleared.
    write("other");
    assert_eq!(session(&settings).await?.user_name, "with_certificate");
    NpgsqlConnection::clear_pool(&NpgsqlConnection::new(&settings.to_string())?);
    assert!(session(&settings).await.is_err());
    std::fs::remove_file(&file).unwrap();
    Ok(())
}

/// The type of a parameter comes from the column that it is compared with.
#[tokio::test]
async fn kinds_of_dates() -> Result<()> {
    #[derive(Debug, Entity, Default)]
    struct Event {
        id: i32,
        at: DateTime,
        #[column(type_name = "timestamp")]
        local: Option<DateTime>,
        deleted: Option<DateTime>,
    }
    #[derive(DbContext)]
    struct Events {
        context: DbContext,
        events: DbSet<Event>,
    }
    let Some(database) = TempDatabase::new() else { return Ok(()) };
    let mut settings = database.settings();
    // The result doesn't depend on it.
    settings.timezone = Some("Asia/Kathmandu".into());
    let db = Events::new(DbContextOptionsBuilder::new().use_npgsql(settings.to_string()).options())?;
    db.database().ensure_created_async().await?;
    let day = DateTime::new_hms(2026, 3, 4, 23, 0, 0)?;
    let utc = day.specify_kind(DateTimeKind::Utc);
    // A save with several of them, some without a value.
    db.events.add_range([Some(day), None, Some(day)].map(|local| Event { at: utc, local, ..Default::default() }))?;
    db.save_changes_async().await?;
    for _ in 0..2 {
        assert_eq!(db.events.where_(|e| e.at.eq(utc)).count_async().await?, 3);
        assert_eq!(db.events.where_(|e| e.local.eq(day)).count_async().await?, 2);
        assert_eq!(db.events.where_(|e| e.at.day().eq(4)).count_async().await?, 3);
        assert_eq!(db.events.where_(|e| e.at.is_in([utc])).count_async().await?, 3);
    }
    let error = db.events.where_(|e| e.at.eq(day)).count_async().await.unwrap_err();
    assert!(error.message().contains("Kind=Unspecified"), "{error}");
    let error = db.events.where_(|e| e.local.eq(utc)).count_async().await.unwrap_err();
    assert!(error.message().contains("Kind=UTC"), "{error}");
    assert_eq!(db.events.count_async().await?, 3);

    // The same statement as before, where it was null.
    db.change_tracker().clear();
    db.events.add(Event { at: utc, deleted: Some(utc), ..Default::default() })?;
    db.save_changes_async().await?;
    db.events.add(Event { at: utc, deleted: Some(day), ..Default::default() })?;
    let error = db.save_changes_async().await.unwrap_err();
    assert!(error.inner_exception().unwrap().message().contains("Kind=Unspecified"), "{error:?}");
    db.change_tracker().clear();

    // Somebody changes the type of the column.
    database.execute("ALTER TABLE events ALTER local TYPE timestamptz").await;
    db.events.add(Event { at: utc, local: Some(utc), ..Default::default() })?;
    db.save_changes_async().await?;

    // What is smaller than a microsecond is cut off, always in the same way.
    let old = DateTimeOffset::new(DateTime::new(2000, 1, 1)?.add_ticks(-1)?.specify_kind(DateTimeKind::Utc))?;
    db.events.add(Event { at: old.utc_date_time(), ..Default::default() })?;
    db.save_changes_async().await?;
    let stored = db.events.as_no_tracking().where_(|e| e.at.eq(old.utc_date_time())).single_async().await?;
    assert_eq!((stored.at.year(), stored.at.ticks()), (1999, old.utc_ticks() - 9));
    Ok(())
}
