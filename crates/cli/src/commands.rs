//! The commands that wrap a cargo command: `build`, `run`, `test`, `clean`,
//! `restore`, `format`, `pack` and `publish`.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use clap::Args;
use serde_json::Value;

use crate::error::{CliError, CliResult};
use crate::metadata::{metadata, package_for_manifest, project_manifest};
use crate::options::{BuildOptions, Configuration, apply_manifest, manifest_path};
use crate::toolchain::{self, Toolchain};

/// `[PROJECT]` plus the build options and `-- <cargo args>`.
#[derive(Debug, Args)]
pub struct BuildArgs {
    /// The project (directory or Cargo.toml). Defaults to the one in the current directory.
    #[arg(value_name = "PROJECT")]
    pub project: Option<PathBuf>,

    #[command(flatten)]
    pub options: BuildOptions,

    /// Extra arguments passed to cargo as-is.
    #[arg(last = true, value_name = "CARGO_ARGS")]
    pub cargo_args: Vec<OsString>,
}

#[derive(Debug, Args)]
pub struct RunArgs {
    /// The project to run (directory or Cargo.toml). Defaults to the one in the current directory.
    #[arg(long, value_name = "PROJECT")]
    pub project: Option<PathBuf>,

    /// The executable to run, when the project has more than one.
    #[arg(long, value_name = "NAME")]
    pub bin: Option<String>,

    #[command(flatten)]
    pub options: BuildOptions,

    /// Arguments passed to the app.
    #[arg(last = true, value_name = "APP_ARGS")]
    pub app_args: Vec<OsString>,
}

#[derive(Debug, Args)]
pub struct TestArgs {
    /// The project (directory or Cargo.toml). Defaults to the one in the current directory.
    #[arg(value_name = "PROJECT")]
    pub project: Option<PathBuf>,

    /// Run only the tests whose names contain this text.
    #[arg(long, value_name = "EXPRESSION")]
    pub filter: Option<String>,

    /// List the tests instead of running them.
    #[arg(short = 't', long)]
    pub list_tests: bool,

    /// Build the tests without running them.
    #[arg(long)]
    pub no_run: bool,

    #[command(flatten)]
    pub options: BuildOptions,

    /// Arguments passed to the test harness (for example --nocapture).
    #[arg(last = true, value_name = "TEST_ARGS")]
    pub test_args: Vec<OsString>,
}

#[derive(Debug, Args)]
pub struct FormatArgs {
    /// The project (directory or Cargo.toml). Defaults to the one in the current directory.
    #[arg(value_name = "PROJECT")]
    pub project: Option<PathBuf>,

    /// Check the formatting without changing files; fails if anything would change.
    #[arg(long)]
    pub verify_no_changes: bool,
}

#[derive(Debug, Args)]
pub struct PublishArgs {
    #[command(flatten)]
    pub build: BuildArgs,

    /// Where to put the published executables. Defaults to target/[<triple>/]<configuration>/publish.
    #[arg(short, long, value_name = "OUTPUT_DIR")]
    pub output: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct PackArgs {
    /// The project (directory or Cargo.toml). Defaults to the one in the current directory.
    #[arg(value_name = "PROJECT")]
    pub project: Option<PathBuf>,

    /// Where to put the package (.crate). Defaults to target/package.
    #[arg(short, long, value_name = "OUTPUT_DIR")]
    pub output: Option<PathBuf>,

    /// Skip building the packaged sources to check them.
    #[arg(long)]
    pub no_build: bool,

    /// Don't download packages; use only what is already restored.
    #[arg(long)]
    pub no_restore: bool,

    /// Extra arguments passed to cargo as-is.
    #[arg(last = true, value_name = "CARGO_ARGS")]
    pub cargo_args: Vec<OsString>,
}

fn run_status(mut command: Command) -> CliResult {
    let program = command.get_program().to_string_lossy().into_owned();
    let status = command.status().map_err(|e| CliError::io(format_args!("run {program}"), &e))?;
    Ok(toolchain::exit_code(status))
}

/// A cargo command for `subcommand` with the project and build options applied.
fn cargo_for(
    toolchain: &Toolchain,
    subcommand: &str,
    project: Option<&Path>,
    options: &BuildOptions,
) -> CliResult<Command> {
    let manifest = manifest_path(project)?;
    let target = options.resolve_target(toolchain)?;
    let mut command = toolchain.cargo(subcommand);
    apply_manifest(&mut command, manifest.as_deref());
    options.apply(&mut command, &options.configuration_or(Configuration::Debug), target.as_deref());
    Ok(command)
}

pub fn build(args: &BuildArgs) -> CliResult {
    let toolchain = toolchain::ensure()?;
    toolchain.require_linker()?;
    let mut command = cargo_for(&toolchain, "build", args.project.as_deref(), &args.options)?;
    command.args(&args.cargo_args);
    run_status(command)
}

pub fn run(args: &RunArgs) -> CliResult {
    let toolchain = toolchain::ensure()?;
    toolchain.require_linker()?;
    let mut command = cargo_for(&toolchain, "run", args.project.as_deref(), &args.options)?;
    if let Some(bin) = &args.bin {
        command.args(["--bin", bin]);
    }
    if !args.app_args.is_empty() {
        command.arg("--").args(&args.app_args);
    }
    run_status(command)
}

pub fn test(args: &TestArgs) -> CliResult {
    let toolchain = toolchain::ensure()?;
    toolchain.require_linker()?;
    let mut command = cargo_for(&toolchain, "test", args.project.as_deref(), &args.options)?;
    if args.no_run {
        command.arg("--no-run");
    }
    if let Some(filter) = &args.filter {
        command.arg(filter);
    }
    if args.list_tests || !args.test_args.is_empty() {
        command.arg("--");
        if args.list_tests {
            command.arg("--list");
        }
        command.args(&args.test_args);
    }
    run_status(command)
}

pub fn clean(args: &BuildArgs) -> CliResult {
    let toolchain = toolchain::ensure()?;
    let manifest = manifest_path(args.project.as_deref())?;
    let mut command = toolchain.cargo("clean");
    apply_manifest(&mut command, manifest.as_deref());
    // Without -c, clean everything like `cargo clean`; with it, just that profile.
    if let Some(configuration) = &args.options.configuration {
        command.args(match configuration {
            Configuration::Debug => vec!["--profile".to_owned(), "dev".to_owned()],
            other => other.cargo_args(),
        });
    }
    let target = args.options.target().map(|t| toolchain.target_name(t));
    args.options.apply_without_profile(&mut command, target.as_deref());
    command.args(&args.cargo_args);
    run_status(command)
}

pub fn restore(args: &BuildArgs) -> CliResult {
    let toolchain = toolchain::ensure()?;
    let manifest = manifest_path(args.project.as_deref())?;
    let target = args.options.resolve_target(&toolchain)?;
    let mut command = toolchain.cargo("fetch");
    apply_manifest(&mut command, manifest.as_deref());
    args.options.apply_without_profile(&mut command, target.as_deref());
    command.args(&args.cargo_args);
    run_status(command)
}

pub fn format(args: &FormatArgs) -> CliResult {
    let toolchain = toolchain::ensure()?;
    let manifest = manifest_path(args.project.as_deref())?;
    let mut command = toolchain.cargo("fmt");
    apply_manifest(&mut command, manifest.as_deref());
    if args.verify_no_changes {
        command.arg("--check");
    }
    run_status(command)
}

pub fn pack(args: &PackArgs) -> CliResult {
    let toolchain = toolchain::ensure()?;
    if !args.no_build {
        toolchain.require_linker()?;
    }
    let manifest = manifest_path(args.project.as_deref())?;
    let manifest = project_manifest(&toolchain, manifest.as_deref())?;
    let mut command = toolchain.cargo("package");
    command.arg("--manifest-path").arg(&manifest);
    // Like `dotnet pack`, packing doesn't require a clean git working tree.
    command.arg("--allow-dirty");
    if args.no_build {
        command.arg("--no-verify");
    }
    if args.no_restore {
        command.arg("--offline");
    }
    command.args(&args.cargo_args);
    let code = run_status(command)?;
    if code != 0 {
        if crate::packages::has_rustnet_dependency(&toolchain, &manifest, false).unwrap_or(false) {
            eprintln!(
                "note: rustnet is not on crates.io yet, and crates.io packages may only depend on crates.io \
                 packages, so a library that uses rustnet can't be packed until rustnet is published there."
            );
        }
        return Ok(code);
    }

    let metadata = metadata(&toolchain, Some(&manifest), true, true)?;
    let package = package_for_manifest(&metadata, &manifest)
        .ok_or_else(|| CliError::new(format!("{} is a workspace, not a project", manifest.display())))?;
    let file = format!(
        "{}-{}.crate",
        package["name"].as_str().unwrap_or_default(),
        package["version"].as_str().unwrap_or_default()
    );
    let target_dir = PathBuf::from(metadata["target_directory"].as_str().unwrap_or("target"));
    let crate_file = target_dir.join("package").join(&file);
    let destination = match &args.output {
        Some(output) => {
            std::fs::create_dir_all(output)
                .map_err(|e| CliError::io(format_args!("create {}", output.display()), &e))?;
            let destination = output.join(&file);
            std::fs::copy(&crate_file, &destination).map_err(|e| {
                CliError::io(format_args!("copy {} to {}", crate_file.display(), destination.display()), &e)
            })?;
            destination
        }
        None => crate_file,
    };
    println!("Successfully created package '{}'.", destination.display());
    Ok(0)
}

pub fn publish(args: &PublishArgs) -> CliResult {
    let toolchain = toolchain::ensure()?;
    toolchain.require_linker()?;
    let options = &args.build.options;
    let configuration = options.configuration_or(Configuration::Release);
    let manifest = manifest_path(args.build.project.as_deref())?;
    let manifest = project_manifest(&toolchain, manifest.as_deref())?;
    let metadata = metadata(&toolchain, Some(&manifest), true, options.no_restore)?;
    let members: Vec<&Value> = metadata["workspace_members"].as_array().map(|m| m.iter().collect()).unwrap_or_default();
    let target = options.resolve_target(&toolchain)?;

    let output = match &args.output {
        Some(output) => output.clone(),
        None => {
            let mut dir = PathBuf::from(metadata["target_directory"].as_str().unwrap_or("target"));
            if let Some(target) = &target {
                dir.push(target);
            }
            dir.join(configuration.output_dir_name()).join("publish")
        }
    };

    let mut command = toolchain.cargo("build");
    command.arg("--manifest-path").arg(&manifest);
    options.apply(&mut command, &configuration, target.as_deref());
    command.args(["--message-format", "json-render-diagnostics"]).args(&args.build.cargo_args);
    command.stdout(Stdio::piped());
    let mut child = command.spawn().map_err(|e| CliError::io("run cargo build", &e))?;
    let stdout = child.stdout.take().ok_or_else(|| CliError::new("could not read cargo's output"))?;
    let mut executables = Vec::new();
    for line in BufReader::new(stdout).lines() {
        let line = line.map_err(|e| CliError::io("read cargo's output", &e))?;
        if let Some(found) = published_executable(&line, &members) {
            executables.push(found);
        }
    }
    let status = child.wait().map_err(|e| CliError::io("wait for cargo build", &e))?;
    if !status.success() {
        return Ok(toolchain::exit_code(status));
    }
    if executables.is_empty() {
        return Err(CliError::new(
            "the project has no executables to publish. Libraries are packaged with `rustnet pack`.",
        ));
    }

    std::fs::create_dir_all(&output).map_err(|e| CliError::io(format_args!("create {}", output.display()), &e))?;
    // One project can have several executables.
    let projects: BTreeSet<&PathBuf> = executables.iter().filter_map(|published| published.project.as_ref()).collect();
    let mut content = BTreeMap::new();
    for project in projects {
        let files = publish_content(project, &output)
            .map_err(|e| CliError::io(format_args!("list the settings and pages of {}", project.display()), &e))?;
        for file in files {
            if let Some(other) = content.insert(file.clone(), project) {
                return Err(CliError::new(format!(
                    "{} and {} both publish '{}'. Publish one project at a time, each to its own folder.",
                    other.display(),
                    project.display(),
                    file.display()
                )));
            }
        }
    }
    for Published { name, executable, .. } in &executables {
        let file_name =
            executable.file_name().ok_or_else(|| CliError::new("cargo reported an executable without a name"))?;
        let destination = output.join(file_name);
        std::fs::copy(executable, &destination).map_err(|e| {
            CliError::io(format_args!("copy {} to {}", executable.display(), destination.display()), &e)
        })?;
        println!("  {name} -> {}", destination.display());
    }
    for (file, project) in &content {
        let (from, to) = (project.join(file), output.join(file));
        replace_file(&from, &to)
            .map_err(|e| CliError::io(format_args!("copy {} to {}", from.display(), to.display()), &e))?;
    }
    Ok(0)
}

/// The paths in `project` of `appsettings.json`, `appsettings.*.json` and the
/// files in `wwwroot`, which the .NET SDK also publishes with an application.
/// Like there, empty folders are left out.
fn publish_content(project: &Path, output: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(project)? {
        let entry = entry?;
        let name = entry.file_name();
        let is_settings = name.to_str().is_some_and(|name| {
            name == "appsettings.json" || (name.starts_with("appsettings.") && name.ends_with(".json"))
        });
        if is_settings && entry.path().is_file() {
            files.push(name.into());
        } else if name == "wwwroot" && entry.path().is_dir() {
            // An output inside the folder isn't part of the pages.
            let skip: Vec<PathBuf> = [output.to_owned(), output.join("wwwroot")]
                .iter()
                .filter_map(|path| path.canonicalize().ok())
                .collect();
            list_files(project, Path::new("wwwroot"), &skip, &mut files)?;
        }
    }
    Ok(files)
}

fn list_files(project: &Path, folder: &Path, skip: &[PathBuf], files: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(project.join(folder))? {
        let entry = entry?;
        let path = folder.join(entry.file_name());
        // Symbolic links to folders could go in circles, so they are left out.
        if entry.file_type()?.is_dir() {
            if !skip.contains(&entry.path().canonicalize()?) {
                list_files(project, &path, skip, files)?;
            }
        } else if entry.path().is_file() {
            files.push(path);
        }
    }
    Ok(())
}

/// Copies a file. The one that was there before may be read-only, or may be
/// the file itself, which copying would empty; and it stays if this fails.
fn replace_file(from: &Path, to: &Path) -> std::io::Result<()> {
    if to.canonicalize().is_ok_and(|to| from.canonicalize().is_ok_and(|from| from == to)) {
        return Ok(());
    }
    // Short, as the name of the file may be as long as names can be.
    let temporary = to.with_file_name(format!(".publish-{}", std::process::id()));
    if let Some(folder) = to.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let copied = std::fs::copy(from, &temporary).and_then(|_| {
        // Windows doesn't replace read-only files.
        #[cfg(windows)]
        if let Ok(metadata) = std::fs::metadata(to) {
            let mut permissions = metadata.permissions();
            #[expect(
                clippy::permissions_set_readonly_false,
                reason = "on Windows it is only an attribute of the file"
            )]
            permissions.set_readonly(false);
            std::fs::set_permissions(to, permissions)?;
        }
        std::fs::rename(&temporary, to)
    });
    if copied.is_err() {
        // The first error says more than one from here.
        drop(std::fs::remove_file(&temporary));
    }
    copied
}

/// An executable that cargo built.
#[derive(Debug, PartialEq)]
pub(crate) struct Published {
    pub(crate) name: String,
    pub(crate) executable: PathBuf,
    /// The folder of its package.
    project: Option<PathBuf>,
}

/// The executable when `line` is cargo's JSON message for a binary target of a
/// workspace member.
pub(crate) fn published_executable(line: &str, members: &[&Value]) -> Option<Published> {
    let message: Value = serde_json::from_str(line).ok()?;
    if message["reason"] != "compiler-artifact" || !members.contains(&&message["package_id"]) {
        return None;
    }
    let is_bin = message["target"]["kind"].as_array()?.iter().any(|k| k == "bin");
    let executable = message["executable"].as_str()?;
    is_bin.then(|| Published {
        name: message["target"]["name"].as_str().unwrap_or_default().to_owned(),
        executable: PathBuf::from(executable),
        project: message["manifest_path"].as_str().and_then(|path| Path::new(path).parent()).map(Path::to_owned),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publish_copies_settings_and_pages() {
        let dir = tempfile::tempdir().unwrap();
        let (project, output) = (dir.path().join("app"), dir.path().join("out"));
        std::fs::create_dir_all(project.join("wwwroot/images")).unwrap();
        std::fs::create_dir_all(&output).unwrap();
        let files = ["appsettings.json", "appsettings.Production.json", "wwwroot/images/a.png"];
        for file in files.iter().chain(&["Cargo.toml", "appsettings.txt", "secrets.json"]) {
            std::fs::write(project.join(file), file).unwrap();
        }
        let publish = |output: &Path| {
            let published = publish_content(&project, output).unwrap();
            published.iter().for_each(|file| replace_file(&project.join(file), &output.join(file)).unwrap());
            published.len()
        };
        // The second time overwrites a read-only file.
        let mut permissions = std::fs::metadata(project.join(files[2])).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(project.join(files[2]), permissions).unwrap();
        assert_eq!([publish(&output), publish(&output)], [3, 3]);
        for file in files {
            assert_eq!(std::fs::read_to_string(output.join(file)).unwrap(), file);
        }
        assert_eq!(std::fs::read_dir(&output).unwrap().count(), 3);
        // Outputs in the project itself.
        for folder in ["", "wwwroot", "wwwroot/download"] {
            let output = project.join(folder);
            std::fs::create_dir_all(&output).unwrap();
            publish(&output);
            let count = publish_content(&project, &output).unwrap().len();
            assert_eq!(publish(&output), count, "{folder}");
            for file in files {
                assert_eq!(std::fs::read_to_string(project.join(file)).unwrap(), file, "{folder}");
            }
        }
        // What was there stays if copying fails.
        replace_file(&project.join("missing"), &output.join(files[0])).unwrap_err();
        assert_eq!(std::fs::read_to_string(output.join(files[0])).unwrap(), files[0]);
        assert_eq!(std::fs::read_dir(&output).unwrap().count(), 3);
    }

    #[test]
    fn publish_picks_member_binaries_only() {
        let app = serde_json::json!("path+file:///app#0.1.0");
        let members = [&app];
        let bin = r#"{"reason":"compiler-artifact","package_id":"path+file:///app#0.1.0","manifest_path":"/app/Cargo.toml","target":{"kind":["bin"],"name":"app"},"executable":"/app/target/release/app"}"#;
        assert_eq!(
            published_executable(bin, &members),
            Some(Published {
                name: "app".into(),
                executable: "/app/target/release/app".into(),
                project: Some("/app".into()),
            })
        );
        let lib = r#"{"reason":"compiler-artifact","package_id":"path+file:///app#0.1.0","target":{"kind":["lib"],"name":"app"},"executable":null}"#;
        assert_eq!(published_executable(lib, &members), None);
        let dep = r#"{"reason":"compiler-artifact","package_id":"registry+x#dep@1.0.0","target":{"kind":["bin"],"name":"dep"},"executable":"/x"}"#;
        assert_eq!(published_executable(dep, &members), None);
        assert_eq!(published_executable(r#"{"reason":"build-finished","success":true}"#, &members), None);
        assert_eq!(published_executable("not json", &members), None);
    }
}
