//! The options shared by `build`, `run`, `test`, `clean`, `restore` and
//! `publish`, with the dotnet spellings mapped onto cargo flags.

use std::path::{Path, PathBuf};
use std::process::Command;

use clap::{Args, ValueEnum};

use crate::error::{CliError, CliResult};
use crate::toolchain::Toolchain;

/// `-c|--configuration`: `Debug` and `Release` map to cargo's `dev` and
/// `release` profiles; any other name is a custom `[profile.<name>]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Configuration {
    Debug,
    Release,
    Custom(String),
}

impl Configuration {
    /// Parses a configuration name; `Debug`/`Release` ignore case like MSBuild.
    pub fn parse(name: &str) -> Result<Self, String> {
        if name.eq_ignore_ascii_case("debug") || name == "dev" {
            Ok(Self::Debug)
        } else if name.eq_ignore_ascii_case("release") {
            Ok(Self::Release)
        } else if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            Ok(Self::Custom(name.to_owned()))
        } else {
            Err(format!("'{name}' is not a valid configuration name (use Debug, Release or a cargo profile name)"))
        }
    }

    /// The cargo flags selecting this profile.
    pub fn cargo_args(&self) -> Vec<String> {
        match self {
            Self::Debug => Vec::new(),
            Self::Release => vec!["--release".into()],
            Self::Custom(name) => vec!["--profile".into(), name.clone()],
        }
    }

    /// The directory under `target/` (or `target/<triple>/`) that cargo writes
    /// this profile's output to.
    pub fn output_dir_name(&self) -> &str {
        match self {
            Self::Debug => "debug",
            Self::Release => "release",
            Self::Custom(name) => name,
        }
    }
}

/// .NET runtime identifiers and the Rust target triples they correspond to.
/// Anything else given to `-r` is passed to cargo as a target triple.
pub const RUNTIME_IDENTIFIERS: &[(&str, &str)] = &[
    ("win-x64", "x86_64-pc-windows-msvc"),
    ("win-x86", "i686-pc-windows-msvc"),
    ("win-arm64", "aarch64-pc-windows-msvc"),
    ("linux-x64", "x86_64-unknown-linux-gnu"),
    ("linux-x86", "i686-unknown-linux-gnu"),
    ("linux-arm64", "aarch64-unknown-linux-gnu"),
    ("linux-arm", "armv7-unknown-linux-gnueabihf"),
    ("linux-musl-x64", "x86_64-unknown-linux-musl"),
    ("linux-musl-arm64", "aarch64-unknown-linux-musl"),
    ("linux-musl-arm", "armv7-unknown-linux-musleabihf"),
    ("linux-riscv64", "riscv64gc-unknown-linux-gnu"),
    ("osx-x64", "x86_64-apple-darwin"),
    ("osx-arm64", "aarch64-apple-darwin"),
    ("freebsd-x64", "x86_64-unknown-freebsd"),
    ("android-arm64", "aarch64-linux-android"),
    ("ios-arm64", "aarch64-apple-ios"),
    ("browser-wasm", "wasm32-unknown-unknown"),
    ("wasi-wasm", "wasm32-wasip1"),
];

/// Maps a .NET runtime identifier (`linux-x64`, `osx-arm64`, case-insensitive)
/// to a Rust target triple; other values are taken to be triples already.
pub fn target_triple(runtime: &str) -> &str {
    RUNTIME_IDENTIFIERS.iter().find(|(rid, _)| rid.eq_ignore_ascii_case(runtime)).map_or(runtime, |(_, triple)| triple)
}

/// `-v|--verbosity`, with MSBuild's level names and abbreviations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Verbosity {
    #[value(alias = "q")]
    Quiet,
    #[value(alias = "m")]
    Minimal,
    #[value(alias = "n")]
    Normal,
    #[value(alias = "d")]
    Detailed,
    #[value(alias = "diag")]
    Diagnostic,
}

impl Verbosity {
    /// The matching cargo flag, if any.
    pub fn cargo_arg(self) -> Option<&'static str> {
        match self {
            Self::Quiet => Some("--quiet"),
            Self::Minimal | Self::Normal => None,
            Self::Detailed => Some("--verbose"),
            Self::Diagnostic => Some("-vv"),
        }
    }
}

/// `-c`, `-r`, `-v` and `--no-restore`.
#[derive(Debug, Clone, Args)]
pub struct BuildOptions {
    /// The configuration to build: Debug (default), Release, or a custom cargo profile name.
    #[arg(short, long, value_name = "CONFIGURATION", value_parser = Configuration::parse)]
    pub configuration: Option<Configuration>,

    /// The target runtime: a .NET runtime identifier (linux-x64, win-arm64, osx-arm64, ...) or a Rust
    /// target triple.
    #[arg(short, long, value_name = "RUNTIME_IDENTIFIER")]
    pub runtime: Option<String>,

    /// Output verbosity. The short forms q, m, n, d and diag work too.
    #[arg(short, long, value_name = "LEVEL")]
    pub verbosity: Option<Verbosity>,

    /// Don't download packages; use only what is already restored (cargo --offline).
    #[arg(long)]
    pub no_restore: bool,
}

impl BuildOptions {
    /// The configuration, defaulting to `default`.
    pub fn configuration_or(&self, default: Configuration) -> Configuration {
        self.configuration.clone().unwrap_or(default)
    }

    /// The target triple for `-r`, if given.
    pub fn target(&self) -> Option<&str> {
        self.runtime.as_deref().map(target_triple)
    }

    /// The target triple to build for, readied with the toolchain (see
    /// [`Toolchain::prepare_target`]).
    pub fn resolve_target(&self, toolchain: &Toolchain) -> CliResult<Option<String>> {
        self.target().map(|t| toolchain.prepare_target(t)).transpose()
    }

    /// Adds the flags for these options to a cargo command, building with
    /// `configuration` for `target` (from [`resolve_target`](Self::resolve_target)).
    pub fn apply(&self, command: &mut Command, configuration: &Configuration, target: Option<&str>) {
        command.args(configuration.cargo_args());
        self.apply_without_profile(command, target);
    }

    /// Adds every flag but the profile (for commands without profiles, like `cargo fetch`).
    pub fn apply_without_profile(&self, command: &mut Command, target: Option<&str>) {
        if let Some(target) = target {
            command.args(["--target", target]);
        }
        if let Some(flag) = self.verbosity.and_then(Verbosity::cargo_arg) {
            command.arg(flag);
        }
        if self.no_restore {
            command.arg("--offline");
        }
    }
}

/// Resolves a `[PROJECT]` argument (a directory or a `Cargo.toml`) to a
/// manifest path. `None` lets cargo search from the current directory.
pub fn manifest_path(project: Option<&Path>) -> CliResult<Option<PathBuf>> {
    let Some(project) = project else { return Ok(None) };
    let manifest = if project.is_dir() { project.join("Cargo.toml") } else { project.to_path_buf() };
    if manifest.is_file() {
        Ok(Some(manifest))
    } else if project.is_dir() {
        Err(CliError::new(format!("'{}' does not contain a Cargo.toml project file", project.display())))
    } else {
        Err(CliError::new(format!("the project file '{}' does not exist", project.display())))
    }
}

/// Adds `--manifest-path` for `manifest`, if there is one.
pub fn apply_manifest(command: &mut Command, manifest: Option<&Path>) {
    if let Some(manifest) = manifest {
        command.arg("--manifest-path").arg(manifest);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(command: &Command) -> Vec<String> {
        command.get_args().map(|a| a.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn configurations_map_to_profiles() {
        assert_eq!(Configuration::parse("Debug"), Ok(Configuration::Debug));
        assert_eq!(Configuration::parse("release"), Ok(Configuration::Release));
        assert_eq!(Configuration::parse("RELEASE").unwrap().cargo_args(), ["--release"]);
        assert_eq!(Configuration::parse("bench-lto").unwrap().cargo_args(), ["--profile", "bench-lto"]);
        assert!(Configuration::parse("../x").is_err());
        assert!(Configuration::parse("").is_err());
        assert_eq!(Configuration::Debug.output_dir_name(), "debug");
        assert_eq!(Configuration::Custom("ci".into()).output_dir_name(), "ci");
    }

    #[test]
    fn runtime_identifiers_map_to_triples() {
        assert_eq!(target_triple("linux-x64"), "x86_64-unknown-linux-gnu");
        assert_eq!(target_triple("OSX-ARM64"), "aarch64-apple-darwin");
        assert_eq!(target_triple("win-arm64"), "aarch64-pc-windows-msvc");
        assert_eq!(target_triple("x86_64-unknown-linux-musl"), "x86_64-unknown-linux-musl");
    }

    #[test]
    fn build_options_become_cargo_flags() {
        let options = BuildOptions {
            configuration: Some(Configuration::Release),
            runtime: Some("linux-musl-x64".into()),
            verbosity: Some(Verbosity::Detailed),
            no_restore: true,
        };
        let mut command = Command::new("cargo");
        options.apply(&mut command, &options.configuration_or(Configuration::Debug), options.target());
        assert_eq!(args(&command), ["--release", "--target", "x86_64-unknown-linux-musl", "--verbose", "--offline"]);

        let quiet =
            BuildOptions { configuration: None, runtime: None, verbosity: Some(Verbosity::Quiet), no_restore: false };
        let mut command = Command::new("cargo");
        quiet.apply(&mut command, &quiet.configuration_or(Configuration::Debug), quiet.target());
        assert_eq!(args(&command), ["--quiet"]);
    }

    #[test]
    fn missing_projects_are_reported() {
        let dir = tempfile::tempdir().unwrap();
        assert!(manifest_path(Some(dir.path())).unwrap_err().to_string().contains("does not contain"));
        assert!(manifest_path(Some(&dir.path().join("nope.toml"))).unwrap_err().to_string().contains("does not exist"));
        std::fs::write(dir.path().join("Cargo.toml"), "").unwrap();
        assert_eq!(manifest_path(Some(dir.path())).unwrap(), Some(dir.path().join("Cargo.toml")));
        assert_eq!(manifest_path(None).unwrap(), None);
    }
}
