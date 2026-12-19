//! Reading `cargo metadata` and `cargo locate-project`.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde_json::Value;

use crate::error::{CliError, CliResult};
use crate::options::apply_manifest;
use crate::toolchain::{Toolchain, describe};

/// Runs `cargo metadata --format-version 1` and parses its output.
pub fn metadata(toolchain: &Toolchain, manifest: Option<&Path>, no_deps: bool, offline: bool) -> CliResult<Value> {
    let mut command = toolchain.cargo("metadata");
    command.args(["--format-version", "1"]);
    if no_deps {
        command.arg("--no-deps");
    }
    if offline {
        command.arg("--offline");
    }
    apply_manifest(&mut command, manifest);
    let output = command.stderr(Stdio::inherit()).output().map_err(|e| CliError::io("run cargo metadata", &e))?;
    if !output.status.success() {
        return Err(CliError::new(format!("cargo metadata failed ({})", describe(output.status))));
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|e| CliError::new(format!("cargo metadata printed invalid JSON: {e}")))
}

/// The manifest of the project a command applies to: `manifest` if given,
/// else the nearest `Cargo.toml` above the current directory.
pub fn project_manifest(toolchain: &Toolchain, manifest: Option<&Path>) -> CliResult<PathBuf> {
    if let Some(manifest) = manifest {
        return std::path::absolute(manifest).map_err(|e| CliError::io("resolve the project path", &e));
    }
    let output = toolchain
        .cargo("locate-project")
        .args(["--message-format", "plain"])
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| CliError::io("run cargo locate-project", &e))?;
    if !output.status.success() {
        return Err(CliError::new(
            "no project found in the current directory or its parents. Pass the project directory, or run \
             `rustnet new` to create one.",
        ));
    }
    Ok(PathBuf::from(String::from_utf8_lossy(&output.stdout).trim()))
}

/// The package in `metadata` whose manifest is `manifest`.
pub fn package_for_manifest<'a>(metadata: &'a Value, manifest: &Path) -> Option<&'a Value> {
    let wanted = normalize(manifest);
    metadata["packages"]
        .as_array()?
        .iter()
        .find(|p| p["manifest_path"].as_str().is_some_and(|m| normalize(Path::new(m)) == wanted))
}

fn normalize(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}
