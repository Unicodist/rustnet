//! `rustnet add|remove|list package` and `reference`, like the dotnet
//! commands. crates.io crates are added by name; .NET package names that
//! rustnet implements (`System.IO`, `Microsoft.Extensions.Options`) turn on
//! the matching feature of the `rustnet` dependency.

use std::path::{Path, PathBuf};

use clap::{Args, Subcommand};
use serde_json::Value;
use toml_edit::{Array, DocumentMut, Item, TableLike};

use crate::error::{CliError, CliResult};
use crate::metadata::{metadata, package_for_manifest, project_manifest};
use crate::new::{RUSTNET_GIT, RUSTNET_REV};
use crate::options::manifest_path;
use crate::toolchain::{self, Toolchain};

/// .NET package names and the `rustnet` crate features that implement them.
pub const DOTNET_PACKAGES: &[(&str, &str)] = &[
    ("System.Collections", "collections"),
    ("System.Collections.Immutable", "immutable"),
    ("System.Collections.Concurrent", "concurrent"),
    ("System.Linq", "linq"),
    ("System.Linq.AsyncEnumerable", "linq-async"),
    ("System.Linq.Async", "linq-async"),
    ("System.IO", "io"),
    ("System.Text.Json", "text-json"),
    ("System.Text.Encodings.Web", "text-json"),
    ("System.Uri", "uri"),
    ("System.Private.Uri", "uri"),
    ("System.Numerics", "numerics"),
    ("System.Runtime.Numerics", "numerics"),
    ("System.Text.RegularExpressions", "regex"),
    ("System.Net.Http", "http"),
    ("System.Net.Http.Json", "http-json"),
    ("System.Security.Cryptography.X509Certificates", "x509-certificates"),
    ("System.Threading", "threading"),
    ("System.Threading.Tasks", "threading"),
    ("System.Threading.Channels", "threading"),
    ("Microsoft.Extensions.DependencyInjection", "dependency-injection"),
    ("Microsoft.Extensions.Primitives", "primitives"),
    ("Microsoft.Extensions.Options", "options"),
    ("Microsoft.Extensions.Configuration", "configuration"),
    ("Microsoft.Extensions.Configuration.Abstractions", "configuration"),
    ("Microsoft.Extensions.Configuration.Binder", "configuration"),
    ("Microsoft.Extensions.Configuration.FileExtensions", "configuration-json"),
    ("Microsoft.Extensions.Configuration.Json", "configuration-json"),
    ("Microsoft.Extensions.Configuration.EnvironmentVariables", "configuration-environment-variables"),
    ("Microsoft.Extensions.Configuration.CommandLine", "configuration-command-line"),
    ("Microsoft.Extensions.Options.ConfigurationExtensions", "options-configuration"),
    ("Microsoft.Extensions.Logging", "logging"),
    ("Microsoft.Extensions.Logging.Abstractions", "logging"),
    ("Microsoft.Extensions.Logging.Configuration", "logging-configuration"),
    ("Microsoft.Extensions.Logging.Console", "logging-console"),
    ("Microsoft.Extensions.Logging.Debug", "logging-debug"),
    ("Microsoft.Extensions.Http", "http-client-factory"),
    ("Microsoft.EntityFrameworkCore", "efcore"),
    ("Microsoft.EntityFrameworkCore.Abstractions", "efcore"),
    ("Microsoft.EntityFrameworkCore.InMemory", "efcore-in-memory"),
    ("Microsoft.EntityFrameworkCore.Design", "efcore-design"),
    ("Microsoft.EntityFrameworkCore.Sqlite", "efcore-sqlite"),
    ("Microsoft.EntityFrameworkCore.Sqlite.Core", "efcore-sqlite"),
    ("Npgsql.EntityFrameworkCore.PostgreSQL", "efcore-postgresql"),
    ("Npgsql", "efcore-postgresql"),
    ("Microsoft.Extensions.Hosting", "hosting"),
    ("Microsoft.Extensions.Hosting.Abstractions", "hosting"),
    ("Microsoft.Extensions.FileProviders.Abstractions", "file-providers"),
    ("Microsoft.Extensions.FileProviders.Physical", "file-providers"),
    ("Microsoft.Extensions.FileProviders.Composite", "file-providers"),
    ("Microsoft.Extensions.Diagnostics.HealthChecks", "health-checks"),
    ("Microsoft.Extensions.Diagnostics.HealthChecks.Abstractions", "health-checks"),
    ("Microsoft.AspNetCore.App", "aspnetcore"),
    ("Microsoft.AspNetCore", "aspnetcore"),
    ("Microsoft.AspNetCore.Http", "aspnetcore"),
    ("Microsoft.AspNetCore.Diagnostics", "aspnetcore"),
    ("Microsoft.AspNetCore.Mvc", "aspnetcore"),
    ("Microsoft.AspNetCore.Routing", "aspnetcore"),
    ("Microsoft.AspNetCore.Server.Kestrel", "aspnetcore"),
    ("Microsoft.AspNetCore.Cors", "aspnetcore"),
    ("Microsoft.AspNetCore.StaticFiles", "aspnetcore"),
    ("Microsoft.AspNetCore.ResponseCompression", "aspnetcore-response-compression"),
    ("Microsoft.AspNetCore.Diagnostics.HealthChecks", "aspnetcore"),
    ("Microsoft.AspNetCore.Authentication", "aspnetcore"),
    ("Microsoft.AspNetCore.Authentication.Cookies", "aspnetcore"),
    ("Microsoft.AspNetCore.CookiePolicy", "aspnetcore"),
    ("Microsoft.AspNetCore.Authorization", "aspnetcore"),
    ("Microsoft.AspNetCore.Authentication.JwtBearer", "aspnetcore-jwt-bearer"),
    ("Microsoft.AspNetCore.DataProtection", "aspnetcore-data-protection"),
    ("Microsoft.AspNetCore.DataProtection.Abstractions", "aspnetcore-data-protection"),
    ("Microsoft.AspNetCore.DataProtection.Extensions", "aspnetcore-data-protection"),
    ("Microsoft.AspNetCore.TestHost", "aspnetcore-test-host"),
    ("Microsoft.AspNetCore.Mvc.Testing", "aspnetcore-mvc-testing"),
    ("Microsoft.IdentityModel.Tokens", "aspnetcore-jwt-bearer"),
    ("Microsoft.IdentityModel.JsonWebTokens", "aspnetcore-jwt-bearer"),
    ("Microsoft.Web.WebView2", "desktop"),
    ("Photino.NET", "desktop"),
];

/// The `rustnet` crate's default features (kept in sync with
/// `crates/rustnet/Cargo.toml` by a test).
pub const DEFAULT_FEATURES: &[&str] = &[
    "collections",
    "immutable",
    "concurrent",
    "linq",
    "linq-async",
    "io",
    "uri",
    "numerics",
    "regex",
    "dependency-injection",
    "options",
    "configuration",
    "configuration-json",
    "configuration-environment-variables",
    "configuration-command-line",
    "options-configuration",
    "logging",
    "logging-configuration",
    "text-json",
];

/// Features that turn on other features, as in `crates/rustnet/Cargo.toml`.
const IMPLIED_FEATURES: &[(&str, &[&str])] = &[
    ("linq", &["collections"]),
    ("linq-async", &["linq"]),
    ("options", &["dependency-injection", "primitives"]),
    ("configuration", &["primitives", "serde"]),
    ("configuration-json", &["configuration"]),
    ("configuration-environment-variables", &["configuration"]),
    ("configuration-command-line", &["configuration"]),
    ("options-configuration", &["options", "configuration"]),
    ("http", &["threading", "uri"]),
    ("json", &["serde"]),
    ("text-json", &["serde"]),
    ("http-json", &["http", "json"]),
    ("http-client-factory", &["http", "logging"]),
    ("efcore", &["threading", "collections", "dependency-injection"]),
    ("efcore-in-memory", &["efcore"]),
    ("efcore-sqlite", &["efcore"]),
    ("efcore-postgresql", &["efcore"]),
    ("efcore-design", &["efcore"]),
    ("logging", &["options"]),
    ("logging-console", &["logging"]),
    ("logging-debug", &["logging"]),
    ("logging-log", &["logging"]),
    ("logging-configuration", &["logging", "configuration"]),
    (
        "hosting",
        &[
            "threading",
            "options-configuration",
            "configuration-json",
            "configuration-environment-variables",
            "configuration-command-line",
            "logging-configuration",
            "logging-console",
            "logging-debug",
        ],
    ),
    ("health-checks", &["threading", "logging"]),
    ("aspnetcore", &["hosting", "json", "file-providers", "health-checks", "x509-certificates"]),
    ("aspnetcore-jwt-bearer", &["aspnetcore"]),
    ("aspnetcore-response-compression", &["aspnetcore"]),
    ("aspnetcore-data-protection", &["aspnetcore"]),
    ("aspnetcore-test-host", &["aspnetcore", "http-json"]),
    ("aspnetcore-mvc-testing", &["aspnetcore-test-host"]),
    ("desktop", &["hosting", "text-json"]),
];

/// The rustnet feature for a .NET package name (case-insensitive).
pub fn dotnet_package_feature(name: &str) -> Option<&'static str> {
    DOTNET_PACKAGES.iter().find(|(package, _)| package.eq_ignore_ascii_case(name)).map(|(_, f)| *f)
}

#[derive(Debug, Args)]
pub struct PackageArgs {
    /// The package: a crates.io crate name, `rustnet`, or a .NET package rustnet implements (System.IO,
    /// Microsoft.Extensions.Options, ...).
    #[arg(value_name = "PACKAGE_NAME")]
    pub name: String,

    /// The project (directory or Cargo.toml). Defaults to the one in the current directory.
    #[arg(long, value_name = "PROJECT")]
    pub project: Option<PathBuf>,

    /// Use a development dependency ([dev-dependencies]), for tests, examples and benchmarks.
    #[arg(long)]
    pub dev: bool,
}

#[derive(Debug, Args)]
pub struct AddPackageArgs {
    #[command(flatten)]
    pub package: PackageArgs,

    /// The version requirement, like 1.2 or =1.2.3. Defaults to the latest version.
    #[arg(short, long)]
    pub version: Option<String>,

    /// Crate features to turn on (comma- or space-separated).
    #[arg(short = 'F', long, value_delimiter = ',')]
    pub features: Vec<String>,

    /// Don't download anything; use only packages that are already restored.
    #[arg(long)]
    pub no_restore: bool,

    /// When adding rustnet itself, reference this local checkout instead of git.
    #[arg(long, value_name = "PATH")]
    pub rustnet_path: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct ListPackageArgs {
    /// The project (directory or Cargo.toml). Defaults to the one in the current directory.
    #[arg(value_name = "PROJECT")]
    pub project: Option<PathBuf>,

    /// Don't download anything to resolve versions.
    #[arg(long)]
    pub no_restore: bool,
}

#[derive(Debug, Args)]
pub struct ReferenceArgs {
    /// The referenced project: its directory or Cargo.toml.
    #[arg(value_name = "PROJECT_PATH")]
    pub reference: PathBuf,

    /// The project to change (directory or Cargo.toml). Defaults to the one in the current directory.
    #[arg(long, value_name = "PROJECT")]
    pub project: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct ListReferenceArgs {
    /// The project (directory or Cargo.toml). Defaults to the one in the current directory.
    #[arg(value_name = "PROJECT")]
    pub project: Option<PathBuf>,
}

/// `rustnet package <add|remove|list>` (the noun-first .NET 10 spelling).
#[derive(Debug, Subcommand)]
pub enum PackageCommand {
    /// Add a package reference to a project.
    Add(AddPackageArgs),
    /// Remove a package reference from a project.
    Remove(PackageArgs),
    /// List the package references of a project.
    List(ListPackageArgs),
}

/// `rustnet reference <add|remove|list>`
#[derive(Debug, Subcommand)]
pub enum ReferenceCommand {
    /// Add a project-to-project reference.
    Add(ReferenceArgs),
    /// Remove a project-to-project reference.
    Remove(ReferenceArgs),
    /// List the project-to-project references of a project.
    List(ListReferenceArgs),
}

pub fn run_package(command: &PackageCommand) -> CliResult {
    match command {
        PackageCommand::Add(args) => add_package(args),
        PackageCommand::Remove(args) => remove_package(args),
        PackageCommand::List(args) => list_packages(args),
    }
}

pub fn run_reference(command: &ReferenceCommand) -> CliResult {
    match command {
        ReferenceCommand::Add(args) => add_reference(args),
        ReferenceCommand::Remove(args) => remove_reference(args),
        ReferenceCommand::List(args) => list_references(args),
    }
}

fn resolve_project(toolchain: &Toolchain, project: Option<&Path>) -> CliResult<PathBuf> {
    let manifest = manifest_path(project)?;
    project_manifest(toolchain, manifest.as_deref())
}

fn status_code(mut command: std::process::Command, what: &str) -> CliResult {
    let status = command.status().map_err(|e| CliError::io(format_args!("run {what}"), &e))?;
    Ok(toolchain::exit_code(status))
}

pub fn add_package(args: &AddPackageArgs) -> CliResult {
    let toolchain = toolchain::ensure()?;
    let manifest = resolve_project(&toolchain, args.package.project.as_deref())?;
    let name = args.package.name.as_str();
    let feature = dotnet_package_feature(name);

    let mut command = toolchain.cargo("add");
    command.arg("--manifest-path").arg(&manifest);
    if args.package.dev {
        command.arg("--dev");
    }
    if args.no_restore {
        command.arg("--offline");
    }

    if feature.is_some() || name == "rustnet" {
        if args.version.is_some() {
            return Err(CliError::new("rustnet comes from git, not crates.io, so --version does not apply to it"));
        }
        command.arg("rustnet");
        if !has_rustnet_dependency(&toolchain, &manifest, args.package.dev)? {
            // `cargo add rustnet` alone would pick the unrelated crates.io crate of that name.
            match &args.rustnet_path {
                Some(path) => {
                    let dependency = crate::new::rustnet_dependency(Some(path), Path::new("."))?;
                    let path = dependency
                        .split('"')
                        .nth(1)
                        .ok_or_else(|| CliError::new("could not resolve --rustnet-path"))?;
                    command.args(["--path", path]);
                }
                None => {
                    command.args(["--git", RUSTNET_GIT]);
                    if let Some(rev) = RUSTNET_REV {
                        command.args(["--rev", rev]);
                    }
                }
            }
        }
        let mut features = args.features.clone();
        if let Some(feature) = feature {
            println!("{name} is part of rustnet: turning on its `{feature}` feature.");
            features.push(feature.to_owned());
        }
        if !features.is_empty() {
            command.arg("--features").arg(features.join(","));
        }
        return status_code(command, "cargo add");
    }

    if name.contains('.') {
        return Err(CliError::new(format!(
            "'{name}' looks like a NuGet package. rustnet implements these .NET packages: {}. For anything else, \
             use the name of a crate from https://crates.io.",
            DOTNET_PACKAGES.iter().map(|(p, _)| *p).collect::<Vec<_>>().join(", ")
        )));
    }
    match &args.version {
        Some(version) => command.arg(format!("{name}@{version}")),
        None => command.arg(name),
    };
    if !args.features.is_empty() {
        command.arg("--features").arg(args.features.join(","));
    }
    status_code(command, "cargo add")
}

pub(crate) fn has_rustnet_dependency(toolchain: &Toolchain, manifest: &Path, dev: bool) -> CliResult<bool> {
    let metadata = metadata(toolchain, Some(manifest), true, true)?;
    let package = package_for_manifest(&metadata, manifest).ok_or_else(|| {
        CliError::new(format!("{} is a workspace, not a project; pass --project", manifest.display()))
    })?;
    let kind = if dev { Some("dev") } else { None };
    Ok(package["dependencies"].as_array().is_some_and(|deps| {
        deps.iter().any(|d| d["name"] == "rustnet" && d["kind"].as_str() == kind && d["target"].is_null())
    }))
}

pub fn remove_package(args: &PackageArgs) -> CliResult {
    let toolchain = toolchain::ensure()?;
    let manifest = resolve_project(&toolchain, args.project.as_deref())?;
    if let Some(feature) = dotnet_package_feature(&args.name) {
        let path = manifest.display().to_string();
        let text = std::fs::read_to_string(&manifest).map_err(|e| CliError::io(format_args!("read {path}"), &e))?;
        let defaults = project_default_features(&toolchain, &manifest);
        let (updated, warning) = remove_rustnet_feature(&text, feature, args.dev, &defaults)
            .map_err(|message| CliError::new(format!("{} is not referenced by {path}: {message}", args.name)))?;
        std::fs::write(&manifest, updated).map_err(|e| CliError::io(format_args!("write {path}"), &e))?;
        println!("Turned off rustnet's `{feature}` feature ({}).", args.name);
        if let Some(warning) = warning {
            eprintln!("warning: {warning}");
        }
        return Ok(0);
    }
    let mut command = toolchain.cargo("remove");
    command.arg("--manifest-path").arg(&manifest).arg(&args.name);
    if args.dev {
        command.arg("--dev");
    }
    status_code(command, "cargo remove")
}

/// The default features of the rustnet version the project uses, which may
/// be older or newer than this CLI. Falls back to the ones the CLI knows
/// when cargo can't tell.
fn project_default_features(toolchain: &Toolchain, manifest: &Path) -> Vec<String> {
    metadata(toolchain, Some(manifest), false, false)
        .ok()
        .and_then(|metadata| rustnet_default_features(&metadata))
        .unwrap_or_else(|| DEFAULT_FEATURES.iter().map(|f| (*f).to_owned()).collect())
}

/// The `default` feature list of the rustnet package in `cargo metadata`.
fn rustnet_default_features(metadata: &Value) -> Option<Vec<String>> {
    let rustnet = metadata["packages"].as_array()?.iter().find(|p| p["name"] == "rustnet")?;
    Some(rustnet["features"]["default"].as_array()?.iter().filter_map(|f| f.as_str().map(str::to_owned)).collect())
}

/// Turns `feature` off in the `rustnet` dependency of a `Cargo.toml`,
/// spelling out the remaining default features when it was a default one.
/// Returns the new text and a warning when another feature still needs it.
pub fn remove_rustnet_feature(
    text: &str,
    feature: &str,
    dev: bool,
    defaults: &[String],
) -> Result<(String, Option<String>), String> {
    let mut doc: DocumentMut = text.parse().map_err(|e| format!("Cargo.toml does not parse: {e}"))?;
    let section = if dev { "dev-dependencies" } else { "dependencies" };
    let dependency = doc
        .get_mut(section)
        .and_then(Item::as_table_like_mut)
        .and_then(|deps| deps.get_mut("rustnet"))
        .and_then(Item::as_table_like_mut)
        .ok_or_else(|| format!("there is no rustnet entry in [{section}]"))?;

    let mut features: Vec<String> = dependency
        .get("features")
        .and_then(Item::as_array)
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
        .unwrap_or_default();
    let defaults_on = default_features_on(dependency);

    let explicit = features.iter().any(|f| f == feature);
    let from_defaults = defaults_on && defaults.iter().any(|f| f == feature);
    if !explicit && !from_defaults {
        return Err(format!("rustnet's `{feature}` feature is not on"));
    }
    features.retain(|f| f != feature);
    if from_defaults {
        for default in defaults.iter().filter(|f| *f != feature) {
            if !features.contains(default) {
                features.push(default.clone());
            }
        }
        dependency.remove("default_features");
        dependency.insert("default-features", toml_edit::value(false));
    }
    if features.is_empty() {
        dependency.remove("features");
    } else {
        dependency.insert("features", Item::Value(features.iter().collect::<Array>().into()));
    }

    let needed_by: Vec<&str> = IMPLIED_FEATURES
        .iter()
        .filter(|(by, implied)| implied.contains(&feature) && features.iter().any(|f| f == by))
        .map(|(by, _)| *by)
        .collect();
    let warning = (!needed_by.is_empty())
        .then(|| format!("`{feature}` stays on because rustnet's `{}` feature needs it", needed_by.join("` and `")));
    if let Some(inline) = doc[section]["rustnet"].as_inline_table_mut() {
        inline.fmt();
    }
    Ok((doc.to_string(), warning))
}

fn default_features_on(dependency: &dyn TableLike) -> bool {
    let flag = dependency.get("default-features").or_else(|| dependency.get("default_features"));
    flag.and_then(Item::as_bool).unwrap_or(true)
}

pub fn list_packages(args: &ListPackageArgs) -> CliResult {
    let toolchain = toolchain::ensure()?;
    let manifest = resolve_project(&toolchain, args.project.as_deref())?;
    let metadata = metadata(&toolchain, Some(&manifest), false, args.no_restore)?;
    let package = package_for_manifest(&metadata, &manifest)
        .ok_or_else(|| CliError::new(format!("{} is a workspace, not a project", manifest.display())))?;
    print!("{}", package_table(&metadata, package));
    Ok(0)
}

/// The `list package` report for `package`.
pub fn package_table(metadata: &Value, package: &Value) -> String {
    let resolved = resolved_versions(metadata, package);
    let deps = package["dependencies"].as_array().map(Vec::as_slice).unwrap_or_default();
    let mut out =
        format!("Project '{}' has the following package references\n", package["name"].as_str().unwrap_or("?"));
    for (kind, title) in [(None, "Top-level Package"), (Some("dev"), "Dev Package"), (Some("build"), "Build Package")] {
        let rows: Vec<[String; 3]> = deps
            .iter()
            .filter(|d| d["kind"].as_str() == kind)
            .map(|d| {
                let name = d["name"].as_str().unwrap_or("?").to_owned();
                let requested = match d["source"].as_str() {
                    Some(s) if s.starts_with("git+") => "(git)".to_owned(),
                    _ if d["path"].is_string() => "(path)".to_owned(),
                    _ => d["req"].as_str().unwrap_or("*").to_owned(),
                };
                let version = resolved.iter().find(|(n, _)| *n == name).map_or("", |(_, v)| v).to_owned();
                [name, requested, version]
            })
            .collect();
        if rows.is_empty() {
            continue;
        }
        let w0 = rows.iter().map(|r| r[0].len()).chain([title.len() - 2]).max().unwrap_or(0) + 2;
        let w1 = rows.iter().map(|r| r[1].len()).chain(["Requested".len()]).max().unwrap_or(0);
        out.push_str(&format!("   {title:w0$}   {:w1$}   Resolved\n", "Requested"));
        for [name, requested, version] in rows {
            out.push_str(&format!("   > {name:w$}   {requested:w1$}   {version}\n", w = w0 - 2));
        }
        out.push('\n');
    }
    if deps.is_empty() {
        out.push_str("   No package references.\n");
    }
    out
}

/// `(package name, resolved version)` for the direct dependencies of `package`.
fn resolved_versions<'a>(metadata: &'a Value, package: &Value) -> Vec<(&'a str, &'a str)> {
    let id = &package["id"];
    let Some(node) = metadata["resolve"]["nodes"].as_array().and_then(|nodes| nodes.iter().find(|n| n["id"] == *id))
    else {
        return Vec::new();
    };
    let packages = metadata["packages"].as_array().map(Vec::as_slice).unwrap_or_default();
    node["deps"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|dep| {
            let p = packages.iter().find(|p| p["id"] == dep["pkg"])?;
            Some((p["name"].as_str()?, p["version"].as_str()?))
        })
        .collect()
}

pub fn add_reference(args: &ReferenceArgs) -> CliResult {
    let toolchain = toolchain::ensure()?;
    let manifest = resolve_project(&toolchain, args.project.as_deref())?;
    let reference = manifest_path(Some(&args.reference))?.unwrap_or_default();
    let reference = std::path::absolute(&reference).map_err(|e| CliError::io("resolve the reference path", &e))?;
    let directory = reference.parent().map_or_else(|| PathBuf::from("."), Path::to_path_buf);
    let mut command = toolchain.cargo("add");
    command.arg("--manifest-path").arg(&manifest).arg("--path").arg(&directory);
    status_code(command, "cargo add")
}

pub fn remove_reference(args: &ReferenceArgs) -> CliResult {
    let toolchain = toolchain::ensure()?;
    let manifest = resolve_project(&toolchain, args.project.as_deref())?;
    let reference = manifest_path(Some(&args.reference))?.unwrap_or_default();
    let reference_metadata = metadata(&toolchain, Some(&reference), true, true)?;
    let name = package_for_manifest(&reference_metadata, &reference)
        .and_then(|p| p["name"].as_str())
        .ok_or_else(|| CliError::new(format!("{} is a workspace, not a project", reference.display())))?;
    let mut command = toolchain.cargo("remove");
    command.arg("--manifest-path").arg(&manifest).arg(name);
    status_code(command, "cargo remove")
}

pub fn list_references(args: &ListReferenceArgs) -> CliResult {
    let toolchain = toolchain::ensure()?;
    let manifest = resolve_project(&toolchain, args.project.as_deref())?;
    let metadata = metadata(&toolchain, Some(&manifest), true, true)?;
    let package = package_for_manifest(&metadata, &manifest)
        .ok_or_else(|| CliError::new(format!("{} is a workspace, not a project", manifest.display())))?;
    let paths: Vec<&str> = package["dependencies"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|d| d["path"].as_str())
        .collect();
    if paths.is_empty() {
        println!("There are no project-to-project references in project {}.", manifest.display());
    } else {
        println!("Project reference(s)\n--------------------");
        for path in paths {
            println!("{path}");
        }
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defaults() -> Vec<String> {
        DEFAULT_FEATURES.iter().map(|f| (*f).to_owned()).collect()
    }

    /// An older rustnet must not get features it doesn't have.
    #[test]
    fn default_features_come_from_the_projects_rustnet() {
        let metadata = serde_json::json!({"packages": [
            {"name": "app", "features": {"default": ["other"]}},
            {"name": "rustnet", "features": {"default": ["io", "uri"], "io": [], "uri": []}},
        ]});
        let defaults = rustnet_default_features(&metadata).unwrap();
        let text = "[dependencies]\nrustnet = { git = \"x\" }\n";
        let (updated, _) = remove_rustnet_feature(text, "uri", false, &defaults).unwrap();
        assert_eq!(
            updated,
            "[dependencies]\nrustnet = { git = \"x\", default-features = false, features = [\"io\"] }\n"
        );
        assert_eq!(rustnet_default_features(&serde_json::json!({"packages": []})), None);
    }

    #[test]
    fn default_features_match_the_umbrella_crate() {
        let manifest: DocumentMut = include_str!("../../rustnet/Cargo.toml").parse().unwrap();
        let defaults: Vec<&str> =
            manifest["features"]["default"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
        assert_eq!(defaults, DEFAULT_FEATURES);
        for (_, feature) in DOTNET_PACKAGES {
            assert!(manifest["features"].get(feature).is_some(), "rustnet has no `{feature}` feature");
        }
        for (by, implied) in IMPLIED_FEATURES {
            let listed: Vec<&str> =
                manifest["features"][by].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
            for f in *implied {
                assert!(listed.contains(f), "`{by}` should imply `{f}`");
            }
        }
    }

    #[test]
    fn dotnet_names_map_to_features() {
        assert_eq!(dotnet_package_feature("System.IO"), Some("io"));
        assert_eq!(dotnet_package_feature("system.uri"), Some("uri"));
        assert_eq!(dotnet_package_feature("microsoft.extensions.options"), Some("options"));
        assert_eq!(dotnet_package_feature("Newtonsoft.Json"), None);
    }

    #[test]
    fn removing_an_explicit_feature() {
        let text =
            "[dependencies]\nrustnet = { git = \"x\", default-features = false, features = [\"io\", \"threading\"] }\n";
        let (updated, warning) = remove_rustnet_feature(text, "threading", false, &defaults()).unwrap();
        assert_eq!(
            updated,
            "[dependencies]\nrustnet = { git = \"x\", default-features = false, features = [\"io\"] }\n"
        );
        assert_eq!(warning, None);
        let (updated, _) = remove_rustnet_feature(&updated, "io", false, &defaults()).unwrap();
        assert_eq!(updated, "[dependencies]\nrustnet = { git = \"x\", default-features = false }\n");
    }

    #[test]
    fn removing_a_default_feature_spells_out_the_rest() {
        let text = "[dependencies]\nrustnet = { git = \"x\" }\n";
        let (updated, warning) = remove_rustnet_feature(text, "collections", false, &defaults()).unwrap();
        let doc: DocumentMut = updated.parse().unwrap();
        let dep = &doc["dependencies"]["rustnet"];
        assert_eq!(dep["default-features"].as_bool(), Some(false));
        let features: Vec<&str> = dep["features"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
        assert_eq!(features, &DEFAULT_FEATURES[1..]);
        assert!(warning.unwrap().contains("`linq`"));
    }

    #[test]
    fn removing_from_a_dependency_table_and_dev_dependencies() {
        let text = "[dev-dependencies.rustnet]\ngit = \"x\"\nfeatures = [\"threading\"]\n";
        let (updated, _) = remove_rustnet_feature(text, "threading", true, &defaults()).unwrap();
        assert_eq!(updated, "[dev-dependencies.rustnet]\ngit = \"x\"\n");
        assert!(
            remove_rustnet_feature(text, "threading", false, &defaults()).unwrap_err().contains("no rustnet entry")
        );
        assert!(remove_rustnet_feature(text, "primitives", true, &defaults()).unwrap_err().contains("not on"));
    }

    #[test]
    fn package_table_lists_requested_and_resolved_versions() {
        let metadata = serde_json::json!({
            "packages": [
                {"id": "app", "name": "app", "version": "0.1.0", "dependencies": [
                    {"name": "serde", "req": "^1", "kind": null, "source": "registry+https://github.com/rust-lang/crates.io-index"},
                    {"name": "rustnet", "req": "*", "kind": null, "source": "git+https://github.com/Unicodist/rustnet"},
                    {"name": "tempfile", "req": "^3", "kind": "dev", "source": "registry+x"}
                ]},
                {"id": "serde-id", "name": "serde", "version": "1.0.200"},
                {"id": "rustnet-id", "name": "rustnet", "version": "0.1.0"},
                {"id": "tempfile-id", "name": "tempfile", "version": "3.10.0"}
            ],
            "resolve": {"nodes": [{"id": "app", "deps": [
                {"pkg": "serde-id"}, {"pkg": "rustnet-id"}, {"pkg": "tempfile-id"}
            ]}]}
        });
        let table = package_table(&metadata, &metadata["packages"][0]);
        assert!(table.starts_with("Project 'app' has the following package references\n"), "{table}");
        assert!(table.contains("> serde             ^1          1.0.200"), "{table}");
        assert!(table.contains("> rustnet           (git)       0.1.0"), "{table}");
        assert!(table.contains("Dev Package"), "{table}");
        assert!(table.contains("> tempfile"), "{table}");
    }
}
