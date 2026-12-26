//! End-to-end tests of the `rustnet` executable.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn rustnet(cwd: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rustnet"));
    command.current_dir(cwd);
    command
}

fn run(command: &mut Command) -> Output {
    command.output().expect("rustnet runs")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn version_and_help() {
    let dir = tempfile::tempdir().unwrap();
    let out = run(rustnet(dir.path()).arg("--version"));
    assert!(out.status.success());
    assert_eq!(text(&out.stdout).trim(), concat!("rustnet ", env!("CARGO_PKG_VERSION")));

    let out = run(&mut rustnet(dir.path()));
    assert!(!out.status.success(), "no arguments prints help and fails like dotnet");
    assert!(text(&out.stderr).contains("Usage: rustnet"));
}

/// Cargo parses every `Cargo.toml` in a git dependency and reports the ones it
/// can't read, so users would see errors about template placeholders.
#[test]
fn template_manifests_are_not_named_cargo_toml() {
    for template in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/templates")).unwrap() {
        let manifest = template.unwrap().path().join("Cargo.toml");
        assert!(!manifest.exists(), "rename {} to Cargo.toml.template", manifest.display());
    }
}

#[test]
fn new_lists_templates() {
    let dir = tempfile::tempdir().unwrap();
    for args in [&["new"][..], &["new", "list"]] {
        let out = run(rustnet(dir.path()).args(args));
        assert!(out.status.success());
        let stdout = text(&out.stdout);
        assert!(stdout.contains("console") && stdout.contains("classlib"), "{stdout}");
    }
    let out = run(rustnet(dir.path()).args(["new", "webforms"]));
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("no template named 'webforms'"));
}

#[test]
fn new_creates_a_project_and_refuses_to_overwrite_it() {
    let dir = tempfile::tempdir().unwrap();
    let out = run(rustnet(dir.path()).args(["new", "console", "-n", "Contoso.App", "--no-restore"]));
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(text(&out.stdout).contains("The template \"Console App\" was created successfully."));

    let project = dir.path().join("Contoso.App");
    let manifest = std::fs::read_to_string(project.join("Cargo.toml")).unwrap();
    assert!(manifest.contains("name = \"contoso-app\""), "{manifest}");
    assert!(manifest.contains("rustnet = { git = \"https://github.com/Unicodist/rustnet\""), "{manifest}");
    assert!(project.join("src/main.rs").is_file());
    assert_eq!(std::fs::read_to_string(project.join(".gitignore")).unwrap(), "/target\n");

    let out = run(rustnet(dir.path()).args(["new", "console", "-n", "Contoso.App", "--no-restore"]));
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("--force"));
    let out = run(rustnet(dir.path()).args(["new", "console", "-n", "Contoso.App", "--no-restore", "--force"]));
    assert!(out.status.success());
}

#[test]
fn new_without_a_name_uses_the_directory() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("Billing");
    std::fs::create_dir(&project).unwrap();
    let out = run(rustnet(&project).args(["new", "classlib", "--no-restore"]));
    assert!(out.status.success(), "{}", text(&out.stderr));
    let manifest = std::fs::read_to_string(project.join("Cargo.toml")).unwrap();
    assert!(manifest.contains("name = \"billing\""), "{manifest}");
    assert!(std::fs::read_to_string(project.join("src/lib.rs")).unwrap().contains("The `billing` library"));
}

#[test]
fn missing_toolchain_is_reported_when_auto_install_is_off() {
    let dir = tempfile::tempdir().unwrap();
    let out = run(rustnet(dir.path())
        .args(["build"])
        .env_clear()
        .env("PATH", dir.path())
        .env("HOME", dir.path())
        .env("USERPROFILE", dir.path())
        .env("RUSTNET_TOOLCHAIN_DIR", dir.path().join("toolchain"))
        .env("RUSTNET_NO_AUTO_INSTALL", "1"));
    assert_eq!(out.status.code(), Some(1));
    let stderr = text(&out.stderr);
    assert!(stderr.contains("the Rust toolchain (cargo) was not found"), "{stderr}");
    assert!(!dir.path().join("toolchain").exists(), "nothing is installed");
}

#[test]
fn sdk_env_reports_the_toolchain_as_json() {
    let dir = tempfile::tempdir().unwrap();
    let out = run(rustnet(dir.path())
        .args(["sdk", "env"])
        .env_clear()
        .env("PATH", dir.path())
        .env("HOME", dir.path())
        .env("USERPROFILE", dir.path())
        .env("RUSTNET_TOOLCHAIN_DIR", dir.path().join("toolchain")));
    assert!(out.status.success(), "{}", text(&out.stderr));
    let missing: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(missing, serde_json::json!({ "version": 1, "installed": false }));
    assert!(!dir.path().join("toolchain").exists(), "sdk env installs nothing");

    // The toolchain running these tests is the user's own.
    let out = run(rustnet(dir.path()).args(["sdk", "env"]));
    assert!(out.status.success(), "{}", text(&out.stderr));
    let found: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(found["installed"], true);
    assert_eq!(found["source"], "user");
    assert_eq!(found["env"], serde_json::json!({}));
    assert!(Path::new(found["cargo"].as_str().unwrap()).is_file(), "{found}");
    assert!(Path::new(found["sysroot"].as_str().unwrap()).join("lib").is_dir(), "{found}");
    assert!(found["release"].as_str().unwrap().starts_with("1."), "{found}");
    assert!(!found["host"].as_str().unwrap().is_empty(), "{found}");
}

/// Creates console and classlib projects against this checkout, then
/// builds, runs, tests and publishes them through the CLI.
#[test]
fn projects_build_run_test_and_publish() {
    let dir = tempfile::tempdir().unwrap();
    // Share a target directory between runs so the framework compiles once.
    let target = repo_root().join("target").join("cli-e2e");
    let cli = |args: &[&str]| {
        let out = run(rustnet(dir.path()).args(args).env("CARGO_TARGET_DIR", &target));
        assert!(out.status.success(), "rustnet {args:?} failed:\n{}\n{}", text(&out.stdout), text(&out.stderr));
        text(&out.stdout)
    };
    let root = repo_root();
    let root = root.to_str().unwrap();

    cli(&["new", "console", "-n", "App", "--rustnet-path", root, "--no-restore"]);
    let stdout = cli(&["run", "--project", "App", "-v", "q"]);
    assert_eq!(stdout, "Hello, World!\n");

    let publish = dir.path().join("publish");
    let stdout = cli(&["publish", "App", "-v", "q", "-o", publish.to_str().unwrap()]);
    assert!(stdout.contains("app -> "), "{stdout}");
    let executable = publish.join(format!("app{}", std::env::consts::EXE_SUFFIX));
    let out = run(&mut Command::new(&executable));
    assert_eq!(text(&out.stdout), "Hello, World!\n");

    cli(&["new", "classlib", "-n", "Lib", "--rustnet-path", root, "--no-restore"]);
    let stdout = cli(&["test", "Lib", "-v", "q"]);
    assert!(stdout.contains("test result: ok. 1 passed"), "{stdout}");

    cli(&["add", "reference", "Lib", "--project", "App"]);
    let stdout = cli(&["list", "reference", "App"]);
    assert!(stdout.contains("Lib"), "{stdout}");
    cli(&["add", "package", "System.Threading.Tasks", "--project", "App", "--no-restore"]);
    let manifest = std::fs::read_to_string(dir.path().join("App/Cargo.toml")).unwrap();
    assert!(manifest.contains("features = [\"threading\"]"), "{manifest}");
    cli(&["remove", "package", "System.Threading.Tasks", "--project", "App"]);
    cli(&["remove", "reference", "Lib", "--project", "App"]);

    // The worker template builds against the generic host and turns on the
    // `hosting` feature, like `Microsoft.Extensions.Hosting` in a .NET worker.
    cli(&["new", "worker", "-n", "Worker", "--rustnet-path", root, "--no-restore"]);
    let manifest = std::fs::read_to_string(dir.path().join("Worker/Cargo.toml")).unwrap();
    assert!(manifest.contains("features = [\"hosting\"]"), "{manifest}");
    assert!(dir.path().join("Worker/appsettings.json").is_file());
    cli(&["build", "Worker", "-v", "q"]);

    // The web templates turn on `aspnetcore`, like the Web SDK.
    for template in ["web", "webapi"] {
        cli(&["new", template, "-n", template, "--rustnet-path", root, "--no-restore"]);
        let manifest = std::fs::read_to_string(dir.path().join(template).join("Cargo.toml")).unwrap();
        assert!(manifest.contains("features = [\"aspnetcore\"]"), "{manifest}");
        cli(&["build", template, "-v", "q"]);
    }

    // The desktop template has its pages inside the executable.
    cli(&["new", "desktop", "-n", "Desk", "--rustnet-path", root, "--no-restore"]);
    let manifest = std::fs::read_to_string(dir.path().join("Desk/Cargo.toml")).unwrap();
    assert!(manifest.contains("features = [\"desktop\"]"), "{manifest}");
    cli(&["build", "Desk", "-v", "q"]);
}

/// `rustnet dev-certs https`, with its files (and on Linux, the browsers'
/// database) in `dir`.
fn dev_certs(dir: &Path, args: &[&str]) -> Output {
    let mut command = rustnet(dir);
    command.args(["dev-certs", "https"]).args(args);
    command.env("RUSTNET_DEV_CERTS_DIR", dir.join("certs")).env("HOME", dir).env_remove("SSL_CERT_DIR");
    run(&mut command)
}

#[test]
fn dev_certs_creates_checks_exports_and_cleans() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(dev_certs(dir.path(), &["--check"]).status.code(), Some(6));

    let out = dev_certs(dir.path(), &[]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(text(&out.stdout).contains("generated successfully"));
    let file = dir.path().join("certs/localhost.pem");
    let created = std::fs::read_to_string(&file).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    }

    assert!(dev_certs(dir.path(), &["--check", "-q"]).status.success());
    let out = dev_certs(dir.path(), &["--export-path", "out/site.pem", "--no-password"]);
    assert!(text(&out.stdout).contains("already present"), "{}", text(&out.stderr));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), created);
    let export = |name| std::fs::read_to_string(dir.path().join("out").join(name)).unwrap();
    assert_eq!(export("site.pem") + &export("site.key"), created);
    assert!(!export("site.pem").contains("PRIVATE"));

    std::fs::write(&file, created.replace("CERTIFICATE", "RUBBISH")).unwrap();
    assert_eq!(dev_certs(dir.path(), &["--check"]).status.code(), Some(6));
    assert!(text(&dev_certs(dir.path(), &[]).stdout).contains("generated successfully"));

    assert!(dev_certs(dir.path(), &["--clean"]).status.success());
    assert!(!file.exists());
    assert_eq!(dev_certs(dir.path(), &["--check"]).status.code(), Some(6));
}

#[test]
#[cfg(target_os = "linux")]
fn dev_certs_trust_on_linux() {
    if Command::new("openssl").arg("version").output().is_err() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    dev_certs(dir.path(), &[]);
    assert_eq!(dev_certs(dir.path(), &["--check", "--trust"]).status.code(), Some(7));
    let out = dev_certs(dir.path(), &["--trust"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let trust = dir.path().join("certs/trust");
    assert!(text(&out.stdout).contains(&format!("SSL_CERT_DIR=\"{}:", trust.display())), "{}", text(&out.stdout));
    assert!(dev_certs(dir.path(), &["--check", "--trust"]).status.success());
    let verify = Command::new("openssl")
        .args(["verify", "-no-CAfile", "-verify_hostname", "localhost", "-purpose", "sslserver", "-CApath"])
        .args([&trust, &dir.path().join("certs/localhost.crt")])
        .output()
        .unwrap();
    assert!(verify.status.success(), "{}", text(&verify.stderr));
    // A lost copy doesn't cost the certificate.
    let copy = dir.path().join("certs/localhost.crt");
    let certificate = std::fs::read(&copy).unwrap();
    std::fs::remove_file(&copy).unwrap();
    assert_eq!(dev_certs(dir.path(), &["--check", "--trust"]).status.code(), Some(7));
    assert!(dev_certs(dir.path(), &[]).status.success());
    assert_eq!(std::fs::read(&copy).unwrap(), certificate);
    assert!(dev_certs(dir.path(), &["--check", "--trust"]).status.success());
    assert!(dev_certs(dir.path(), &["--clean"]).status.success());
    assert!(!trust.exists());
}

/// `rustnet ef` from the first migration to the last, with the contexts in a
/// library and an application that uses it.
#[test]
fn ef_migrations() {
    // The names differ from those of the other test, which uses the same target
    // directory at the same time.
    let dir = tempfile::tempdir().unwrap();
    let target = repo_root().join("target").join("cli-e2e");
    let ef = |args: &[&str]| {
        let mut command = rustnet(dir.path());
        // Without the variables of whoever runs the tests.
        command.env_remove("DOTNET_ENVIRONMENT").env_remove("ASPNETCORE_ENVIRONMENT");
        run(command.args(args).env("CARGO_TARGET_DIR", &target))
    };
    let succeed = |args: &[&str]| {
        let out = ef(args);
        assert!(out.status.success(), "rustnet {args:?} failed:\n{}\n{}", text(&out.stdout), text(&out.stderr));
        (text(&out.stdout), text(&out.stderr))
    };
    let fail = |args: &[&str]| {
        let out = ef(args);
        assert_eq!(out.status.code(), Some(1), "rustnet {args:?}:\n{}\n{}", text(&out.stdout), text(&out.stderr));
        text(&out.stdout) + &text(&out.stderr)
    };
    let root = repo_root();
    let root = root.to_str().unwrap();
    let write = |path: &str, code: &str| std::fs::write(dir.path().join(path), code).unwrap();
    let files = |directory: &str| {
        let entries = std::fs::read_dir(dir.path().join(directory)).unwrap();
        let mut names: Vec<_> = entries.map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    };

    succeed(&["new", "classlib", "-n", "Catalog", "--rustnet-path", root, "--no-restore"]);
    succeed(&["new", "console", "-n", "Shop", "--rustnet-path", root, "--no-restore"]);
    for project in ["Catalog", "Shop"] {
        succeed(&["add", "package", "Microsoft.EntityFrameworkCore.Sqlite", "--project", project, "--no-restore"]);
    }
    let without_migrations = r#"
use rustnet::microsoft::entity_framework_core::*;

#[derive(Entity, Default)]
pub struct Blog {
    pub blog_id: i32,
    pub url: String,
}

#[derive(DbContext)]
pub struct BlogContext {
    context: DbContext,
    pub blogs: DbSet<Blog>,
}

#[derive(DbContext)]
pub struct EmptyContext {
    context: DbContext,
}
"#;
    write("Catalog/src/lib.rs", without_migrations);
    let main = r#"
use catalog::{BlogContext, EmptyContext};
use rustnet::microsoft::entity_framework_core::*;
use rustnet::microsoft::extensions::dependency_injection::*;
use rustnet::system::Result;

fn main() -> Result<()> {
    println!("{:?} {}", std::env::var("DOTNET_ENVIRONMENT").ok(), EF::is_design_time());
    let mut services = ServiceCollection::new();
    services.add_db_context::<BlogContext>(|o| o.use_sqlite("Data Source=blogs.db"));
    services.add_db_context::<EmptyContext>(|o| o.use_sqlite("Data Source=empty.db"));
    services.build_service_provider()?;
    println!("done with {:?}", std::env::args().skip(1).collect::<Vec<_>>());
    Ok(())
}
"#;
    write("Shop/src/main.rs", main);
    succeed(&["add", "reference", "Catalog", "--project", "Shop"]);
    let options = ["-p", "Catalog", "-s", "Shop", "-c", "BlogContext"];
    let with = |args: &[&'static str]| ["ef"].iter().chain(args).chain(&options).copied().collect::<Vec<_>>();

    // Which context?
    let (stdout, stderr) = succeed(&["ef", "dbcontext", "list", "-p", "Shop"]);
    assert_eq!(stdout, "BlogContext\nEmptyContext\n");
    assert!(stderr.contains("Some(\"Development\") true") && !stderr.contains("done with"), "{stderr}");
    let output = fail(&["ef", "migrations", "list", "-p", "Shop"]);
    assert!(output.contains("More than one DbContext was found"), "{output}");

    let output = fail(&with(&["migrations", "add", "First", "-o", "Data/Migrations"]));
    assert!(output.contains("such as 'src/data/migrations'"), "{output}");

    // The first migration, which nobody uses yet.
    let (stdout, stderr) = succeed(&with(&["migrations", "add", "InitialCreate"]));
    assert!(stdout.starts_with("Added src") && stdout.ends_with("_initial_create.rs\n"), "{stdout}");
    assert!(stderr.contains("'pub mod migrations;' in src"), "{stderr}");
    assert!(stderr.contains("'.migrations_assembly(crate::migrations::all)'"), "{stderr}");
    let output = fail(&with(&["migrations", "add", "Second"]));
    assert!(output.contains("but the context doesn't have it"), "{output}");
    assert_eq!(files("Catalog/src/migrations").len(), 2);

    write("Catalog/src/lib.rs", &format!("pub mod migrations;\n{without_migrations}"));
    let main = main.replace(
        "o.use_sqlite(\"Data Source=blogs.db\")",
        "o.use_sqlite_with(\"Data Source=blogs.db\", |o| o.migrations_assembly(catalog::migrations::all))",
    );
    write("Shop/src/main.rs", &main);
    let (stdout, _) = succeed(&with(&["migrations", "has-pending-model-changes"]));
    assert!(stdout.starts_with("No changes have been made"), "{stdout}");
    let (_, stderr) = succeed(&with(&["database", "update"]));
    assert!(stderr.contains("Applying migration '"), "{stderr}");
    // In the directory of the application.
    assert!(dir.path().join("Shop/blogs.db").is_file());

    // The model changes.
    let changed = without_migrations.replace("pub url: String,", "pub url: String,\n    pub rating: i32,");
    write("Catalog/src/lib.rs", &format!("pub mod migrations;\n{changed}"));
    let output = fail(&with(&["migrations", "has-pending-model-changes"]));
    assert!(output.contains("Add a new migration."), "{output}");
    let (stdout, _) = succeed(&with(&["migrations", "add", "AddRating", "--json"]));
    assert!(stdout.contains("_AddRating\""), "{stdout}");
    let (stdout, _) = succeed(&with(&["migrations", "list"]));
    let lines: Vec<_> = stdout.lines().collect();
    assert!(lines[0].ends_with("_InitialCreate") && lines[1].ends_with("_AddRating (Pending)"), "{stdout}");
    succeed(&with(&["database", "update"]));
    let output = fail(&with(&["migrations", "remove"]));
    assert!(output.contains("has already been applied to the database"), "{output}");
    succeed(&with(&["migrations", "remove", "--force"]));
    let names = files("Catalog/src/migrations");
    assert!(names.len() == 2 && names[0].ends_with("_initial_create.rs") && names[1] == "mod.rs", "{names:?}");

    // The files are as rustfmt writes them, and without migrations it still
    // builds.
    let out = ef(&["format", "Catalog", "--verify-no-changes"]);
    assert!(!text(&out.stdout).contains("migrations"), "{}", text(&out.stdout));
    succeed(&with(&["database", "update", "0"]));
    succeed(&with(&["migrations", "remove"]));
    assert_eq!(files("Catalog/src/migrations"), ["mod.rs"]);
    let (stdout, _) = succeed(&with(&["migrations", "list"]));
    assert_eq!(stdout, "No migrations were found.\n");

    // The database is only dropped after a yes.
    assert!(fail(&with(&["database", "drop"])).contains("was not dropped"));
    assert!(dir.path().join("Shop/blogs.db").is_file());
    let (stdout, _) = succeed(&with(&["database", "drop", "--force"]));
    assert_eq!(stdout, "Successfully dropped database 'main'.\n");
    assert!(!dir.path().join("Shop/blogs.db").exists());

    // An application without a container, and one without a context.
    let main = r#"
use rustnet::microsoft::entity_framework_core::*;

fn main() -> rustnet::system::Result<()> {
    if std::env::args().nth(1).is_some() {
        let mut options = DbContextOptionsBuilder::new();
        options.use_sqlite("Data Source=:memory:");
        catalog::BlogContext::new(options.options())?;
    }
    Ok(())
}
"#;
    write("Shop/src/main.rs", main);
    let output = fail(&["ef", "dbcontext", "info", "-p", "Shop"]);
    assert!(output.contains("ended before it created a DbContext"), "{output}");
    let (stdout, _) = succeed(&["ef", "dbcontext", "script", "-p", "Shop", "--", "context"]);
    assert!(stdout.starts_with("CREATE TABLE \"blogs\""), "{stdout}");
    let output = fail(&["ef", "dbcontext", "info", "-p", "Shop", "-c", "Other", "--", "context"]);
    assert!(output.contains("No DbContext named 'Other' was found"), "{output}");
}
