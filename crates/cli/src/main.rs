//! `rustnet`: the command-line tool for rustnet apps, shaped like the
//! `dotnet` CLI. It wraps cargo, and installs a private Rust toolchain on
//! first use when the machine has none.

mod commands;
mod dev_certs;
mod ef;
mod error;
mod metadata;
mod new;
mod options;
mod packages;
mod toolchain;

use std::process::ExitCode;

use clap::{Parser, Subcommand};

use crate::commands::{BuildArgs, FormatArgs, PackArgs, PublishArgs, RunArgs, TestArgs};
use crate::dev_certs::DevCertsCommand;
use crate::ef::EfCommand;
use crate::error::{CliError, CliResult};
use crate::new::NewArgs;
use crate::packages::{
    AddPackageArgs, ListPackageArgs, ListReferenceArgs, PackageArgs, PackageCommand, ReferenceArgs, ReferenceCommand,
};

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Parser)]
#[command(
    name = "rustnet",
    version = VERSION,
    about = "Create, build, run, test and publish rustnet apps.",
    after_help = "Run 'rustnet <COMMAND> --help' for more information on a command.",
    arg_required_else_help = true,
    disable_help_subcommand = true
)]
struct Cli {
    /// Display rustnet and Rust toolchain information.
    #[arg(long, exclusive = true)]
    info: bool,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Create a new project from a template (console, classlib, gitignore).
    New(NewArgs),
    /// Build a project.
    Build(BuildArgs),
    /// Build and run a project.
    Run(RunArgs),
    /// Build a project and run its tests.
    Test(TestArgs),
    /// Build a project in Release and copy its executables to a publish folder.
    Publish(PublishArgs),
    /// Package a library as a .crate file for crates.io.
    Pack(PackArgs),
    /// Delete a project's build output.
    Clean(BuildArgs),
    /// Download a project's packages.
    Restore(BuildArgs),
    /// Format a project's code.
    Format(FormatArgs),
    /// Add a package or project reference to a project.
    #[command(subcommand)]
    Add(AddCommand),
    /// Remove a package or project reference from a project.
    #[command(subcommand)]
    Remove(RemoveCommand),
    /// List a project's package or project references.
    #[command(subcommand)]
    List(ListCommand),
    /// Add, remove or list package references (same as add/remove/list package).
    #[command(subcommand)]
    Package(PackageCommand),
    /// Add, remove or list project references (same as add/remove/list reference).
    #[command(subcommand)]
    Reference(ReferenceCommand),
    /// Create and trust the certificate web apps use for HTTPS during development.
    #[command(subcommand)]
    DevCerts(DevCertsCommand),
    /// Entity Framework Core: add and remove migrations, update and drop databases.
    #[command(subcommand)]
    Ef(EfCommand),
    /// Manage the Rust toolchain rustnet uses.
    #[command(subcommand)]
    Sdk(SdkCommand),
}

#[derive(Debug, Subcommand)]
enum AddCommand {
    /// Add a package: a crates.io crate, or a .NET package rustnet implements (System.IO, ...).
    Package(AddPackageArgs),
    /// Add a project-to-project reference.
    Reference(ReferenceArgs),
}

#[derive(Debug, Subcommand)]
enum RemoveCommand {
    /// Remove a package reference.
    Package(PackageArgs),
    /// Remove a project-to-project reference.
    Reference(ReferenceArgs),
}

#[derive(Debug, Subcommand)]
enum ListCommand {
    /// List package references with their requested and resolved versions.
    Package(ListPackageArgs),
    /// List project-to-project references.
    Reference(ListReferenceArgs),
}

#[derive(Debug, Subcommand)]
enum SdkCommand {
    /// Show which Rust toolchain rustnet uses.
    Check,
    /// Install rustnet's private Rust toolchain (only needed when Rust isn't installed).
    Install,
    /// Update rustnet's private Rust toolchain to the latest stable Rust.
    Update,
    /// Delete rustnet's private Rust toolchain and its download cache.
    Uninstall,
    /// Print, as JSON, where the Rust toolchain is and the environment its tools need (for editors and
    /// other tools). Installs nothing.
    Env,
}

fn main() -> ExitCode {
    restore_sigpipe();
    let cli = Cli::parse();
    let result = if cli.info {
        info()
    } else {
        match cli.command {
            Some(command) => dispatch(command),
            None => Ok(0),
        }
    };
    match result {
        Ok(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::from(u8::try_from(err.code()).unwrap_or(1))
        }
    }
}

/// Rust ignores SIGPIPE, so printing into a closed pipe (`rustnet new list |
/// head -1`) would panic. Restore the default so the CLI just stops, like
/// other command-line tools.
fn restore_sigpipe() {
    #[cfg(unix)]
    // SAFETY: called first thing in `main`, before any other thread exists;
    // setting a signal's disposition to SIG_DFL has no other preconditions.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
}

fn dispatch(command: Command) -> CliResult {
    match command {
        Command::New(args) => new::run(&args),
        Command::Build(args) => commands::build(&args),
        Command::Run(args) => commands::run(&args),
        Command::Test(args) => commands::test(&args),
        Command::Publish(args) => commands::publish(&args),
        Command::Pack(args) => commands::pack(&args),
        Command::Clean(args) => commands::clean(&args),
        Command::Restore(args) => commands::restore(&args),
        Command::Format(args) => commands::format(&args),
        Command::Add(AddCommand::Package(args)) => packages::add_package(&args),
        Command::Add(AddCommand::Reference(args)) => packages::add_reference(&args),
        Command::Remove(RemoveCommand::Package(args)) => packages::remove_package(&args),
        Command::Remove(RemoveCommand::Reference(args)) => packages::remove_reference(&args),
        Command::List(ListCommand::Package(args)) => packages::list_packages(&args),
        Command::List(ListCommand::Reference(args)) => packages::list_references(&args),
        Command::Package(command) => packages::run_package(&command),
        Command::Reference(command) => packages::run_reference(&command),
        Command::DevCerts(DevCertsCommand::Https(args)) => dev_certs::https(&args),
        Command::Ef(command) => ef::run(&command),
        Command::Sdk(command) => sdk(command),
    }
}

fn info() -> CliResult {
    println!("rustnet CLI:");
    println!(" Version:   {VERSION}");
    println!(" Framework: {}", new::rustnet_dependency(None, std::path::Path::new("."))?);
    println!();
    sdk(SdkCommand::Check)
}

fn sdk(command: SdkCommand) -> CliResult {
    match command {
        SdkCommand::Check => {
            println!("Rust toolchain:");
            let Some(toolchain) = toolchain::locate() else {
                println!(" Not installed. rustnet installs a private copy the first time it needs one,");
                println!(" or now with `rustnet sdk install`.");
                return Ok(0);
            };
            match toolchain.private_root() {
                Some(root) => println!(" Source:  private to rustnet ({})", root.display()),
                None => println!(" Source:  your own installation"),
            }
            println!(" cargo:   {}", toolchain.cargo_path().display());
            for tool in ["rustc", "cargo"] {
                let output = if tool == "cargo" {
                    toolchain.cargo("--version").output()
                } else {
                    toolchain.tool(tool).arg("-vV").output()
                };
                match output {
                    Ok(out) if out.status.success() => {
                        for line in String::from_utf8_lossy(&out.stdout).lines() {
                            if let Some(host) = line.strip_prefix("host: ") {
                                println!(" Host:    {host}");
                            } else if line.starts_with(tool) {
                                println!(" {:8} {line}", format!("{tool}:"));
                            }
                        }
                    }
                    Ok(out) => println!(" {tool}: failed ({})", toolchain::describe(out.status)),
                    Err(e) => println!(" {tool}: could not run ({e})"),
                }
            }
            Ok(0)
        }
        SdkCommand::Install => {
            if let Some(toolchain) = toolchain::locate() {
                println!("Rust is already available: {}", toolchain.cargo_path().display());
                return Ok(0);
            }
            toolchain::install().map(|_| 0)
        }
        SdkCommand::Update => {
            let Some(toolchain) = toolchain::locate_private() else {
                return Err(CliError::new(
                    "rustnet has no private toolchain to update. If you installed Rust yourself, run `rustup update`.",
                ));
            };
            let status = toolchain
                .tool("rustup")
                .args(["update", "stable", "--no-self-update"])
                .status()
                .map_err(|e| CliError::io("run rustup", &e))?;
            Ok(toolchain::exit_code(status))
        }
        SdkCommand::Env => {
            println!("{}", sdk_env(toolchain::locate().as_ref()));
            Ok(0)
        }
        SdkCommand::Uninstall => {
            let removed = toolchain::uninstall_private()?;
            if removed.is_empty() {
                println!("rustnet has no private toolchain installed. A Rust you installed yourself is left alone.");
            }
            for dir in removed {
                println!("Removed {}", dir.display());
            }
            Ok(0)
        }
    }
}

/// The JSON document `rustnet sdk env` prints. Format version 1:
///
/// ```json
/// { "version": 1, "installed": true, "source": "private" | "user",
///   "root": "<private toolchain root>" | null, "cargo": "<path>", "rustc": "<path>" | null,
///   "binDir": "<folder to put first on PATH>", "env": { "RUSTUP_HOME": "...", ... },
///   "host": "<triple>" | null, "release": "1.97.0" | null, "commitHash": "<hash>" | null,
///   "sysroot": "<path>" | null }
/// ```
///
/// or `{ "version": 1, "installed": false }`. The rustc details are read from
/// the current folder, so a `rust-toolchain.toml` there is honoured, and are
/// `null` when rustc can't be run.
fn sdk_env(toolchain: Option<&toolchain::Toolchain>) -> serde_json::Value {
    use serde_json::json;
    let Some(toolchain) = toolchain else { return json!({ "version": 1, "installed": false }) };
    let lossy = |path: &std::path::Path| path.to_string_lossy().into_owned();
    let rustc_output = |args: &[&str]| {
        toolchain
            .tool("rustc")
            .args(args)
            .stdin(std::process::Stdio::null())
            // rustup may download the toolchain a rust-toolchain.toml names; let that progress show.
            .stderr(std::process::Stdio::inherit())
            .output()
            .ok()
            .filter(|out| out.status.success())
            .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let version = rustc_output(&["-vV"]).unwrap_or_default();
    let field = |name: &str| {
        version.lines().find_map(|line| line.strip_prefix(name).and_then(|v| v.strip_prefix(": "))).map(str::to_owned)
    };
    let sysroot = rustc_output(&["--print", "sysroot"]).map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
    let rustc_name = format!("rustc{}", std::env::consts::EXE_SUFFIX);
    let rustc = Some(toolchain.bin_dir().join(&rustc_name))
        .filter(|p| p.is_file())
        .or_else(|| toolchain::find_on_path("rustc"));
    let env: serde_json::Map<String, serde_json::Value> =
        toolchain.env_vars().into_iter().map(|(name, value)| (name.to_owned(), lossy(&value).into())).collect();
    json!({
        "version": 1,
        "installed": true,
        "source": if toolchain.private_root().is_some() { "private" } else { "user" },
        "root": toolchain.private_root().map(lossy),
        "cargo": lossy(toolchain.cargo_path()),
        "rustc": rustc.as_deref().map(lossy),
        "binDir": lossy(&toolchain.bin_dir()),
        "env": env,
        "host": field("host"),
        "release": field("release"),
        "commitHash": field("commit-hash"),
        "sysroot": sysroot,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn dotnet_style_invocations_parse() {
        for argv in [
            &["rustnet", "new", "console", "-n", "MyApp", "-o", "out"][..],
            &["rustnet", "build", "-c", "Release", "-r", "linux-x64"],
            &["rustnet", "run", "--project", "app", "--", "--port", "80"],
            &["rustnet", "test", "--filter", "parse", "-v", "q"],
            &["rustnet", "publish", "-c", "Release", "-o", "dist"],
            &["rustnet", "add", "package", "serde", "-v", "1.0", "--features", "derive"],
            &["rustnet", "package", "add", "System.IO"],
            &["rustnet", "remove", "package", "Microsoft.Extensions.Options"],
            &["rustnet", "list", "package"],
            &["rustnet", "add", "reference", "../Lib"],
            &["rustnet", "format", "--verify-no-changes"],
            &["rustnet", "pack", "-o", "nupkgs"],
            &["rustnet", "dev-certs", "https", "-t"],
            &["rustnet", "dev-certs", "https", "--check", "--trust", "-q"],
            &["rustnet", "dev-certs", "https", "--export-path", "cert.pem", "--no-password"],
            &["rustnet", "ef", "migrations", "add", "InitialCreate", "-o", "src/data", "-c", "BlogContext"],
            &["rustnet", "ef", "migrations", "list", "--no-connect", "--json", "--project", "app"],
            &["rustnet", "ef", "migrations", "remove", "-f", "-s", "web"],
            &["rustnet", "ef", "migrations", "has-pending-model-changes", "--configuration", "Release"],
            &["rustnet", "ef", "database", "update", "0", "--connection", "Data Source=a.db", "--", "--port", "80"],
            &["rustnet", "ef", "database", "drop", "--force", "--dry-run", "-v"],
            &["rustnet", "ef", "dbcontext", "list"],
            &["rustnet", "ef", "dbcontext", "info", "--no-restore", "--bin", "app"],
            &["rustnet", "ef", "dbcontext", "script", "-o", "create.sql"],
            &["rustnet", "sdk", "check"],
            &["rustnet", "sdk", "env"],
            &["rustnet", "--info"],
        ] {
            if let Err(e) = Cli::try_parse_from(argv) {
                panic!("{argv:?} failed to parse: {e}");
            }
        }
    }

    #[test]
    fn run_forwards_app_args() {
        let cli = Cli::try_parse_from(["rustnet", "run", "-c", "Release", "--", "a", "--b"]).unwrap();
        let Some(Command::Run(args)) = cli.command else { panic!("not run") };
        assert_eq!(args.app_args, ["a", "--b"]);
        assert_eq!(args.options.configuration, Some(options::Configuration::Release));
    }
}
