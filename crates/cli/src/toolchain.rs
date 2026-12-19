//! Finding the Rust toolchain (`cargo`), and installing a private one with
//! rustup when the machine has none, so that `npm i -g @rustnet/cli` is all
//! a clean machine needs. This plays the part of the .NET SDK that the
//! `dotnet` host finds.
//!
//! A toolchain the user installed (on `PATH`, or in `~/.cargo`) always wins
//! and is never modified. The private toolchain lives next to the `rustnet`
//! executable inside its npm package (`<package>/toolchain/`), with its own
//! `RUSTUP_HOME` and `CARGO_HOME`, and rustup is told not to touch `PATH` or
//! shell profiles, so `npm uninstall` removes everything. When that folder
//! is not writable (a root-owned global install) or the executable was not
//! installed by npm, it goes in the user's data directory instead, and
//! `rustnet sdk uninstall` removes it.

use std::env;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};

use crate::error::{CliError, CliResult};

/// Set to `1` (or any value but `0`/`false`) to stop the CLI from installing
/// Rust by itself; it then reports the missing toolchain instead.
pub const NO_AUTO_INSTALL_ENV: &str = "RUSTNET_NO_AUTO_INSTALL";

/// Overrides where the private toolchain is installed.
pub const TOOLCHAIN_DIR_ENV: &str = "RUSTNET_TOOLCHAIN_DIR";

const EXE_SUFFIX: &str = env::consts::EXE_SUFFIX;

/// A located Rust toolchain.
#[derive(Debug, Clone)]
pub struct Toolchain {
    cargo: PathBuf,
    /// The private toolchain's root, when this is the private toolchain.
    private_root: Option<PathBuf>,
}

impl Toolchain {
    /// The path of the `cargo` executable.
    pub fn cargo_path(&self) -> &Path {
        &self.cargo
    }

    /// The root directory of the private toolchain, or `None` for the user's own.
    pub fn private_root(&self) -> Option<&Path> {
        self.private_root.as_deref()
    }

    /// A `cargo <subcommand>` command with this toolchain's environment.
    pub fn cargo(&self, subcommand: &str) -> Command {
        let mut command = Command::new(&self.cargo);
        command.arg(subcommand);
        self.apply_env(&mut command);
        command
    }

    /// A command running `program` (such as `rustup` or `rustc`) from the
    /// same toolchain as cargo, falling back to `PATH`.
    pub fn tool(&self, program: &str) -> Command {
        let sibling = self.cargo.with_file_name(format!("{program}{EXE_SUFFIX}"));
        let mut command = Command::new(if sibling.is_file() { sibling.into_os_string() } else { program.into() });
        self.apply_env(&mut command);
        command
    }

    fn apply_env(&self, command: &mut Command) {
        if let Some(root) = &self.private_root {
            let homes = PrivateHomes::new(root);
            command.env("RUSTUP_HOME", &homes.rustup).env("CARGO_HOME", &homes.cargo);
            command.env("PATH", prepend_path(&homes.cargo.join("bin")));
        }
    }
}

/// `RUSTUP_HOME` and `CARGO_HOME` of a private toolchain rooted at a directory.
struct PrivateHomes {
    rustup: PathBuf,
    cargo: PathBuf,
}

impl PrivateHomes {
    fn new(root: &Path) -> Self {
        Self { rustup: root.join("rustup"), cargo: root.join("cargo") }
    }

    fn cargo_exe(&self) -> PathBuf {
        self.cargo.join("bin").join(format!("cargo{EXE_SUFFIX}"))
    }
}

/// Finds the toolchain without installing anything: the user's own first,
/// then a private one.
pub fn locate() -> Option<Toolchain> {
    locate_user().or_else(locate_private)
}

/// The user's own toolchain: `$CARGO`, `cargo` on `PATH`, or rustup's default
/// location (`$CARGO_HOME`/`~/.cargo`) when it is not on `PATH` yet.
pub fn locate_user() -> Option<Toolchain> {
    let cargo =
        env::var_os("CARGO").map(PathBuf::from).filter(|p| p.is_file()).or_else(|| find_on_path("cargo")).or_else(
            || Some(user_cargo_home()?.join("bin").join(format!("cargo{EXE_SUFFIX}"))).filter(|p| p.is_file()),
        )?;
    Some(Toolchain { cargo, private_root: None })
}

/// The private toolchain, if one is installed.
pub fn locate_private() -> Option<Toolchain> {
    private_root_candidates().into_iter().find_map(|root| {
        let cargo = PrivateHomes::new(&root).cargo_exe();
        cargo.is_file().then_some(Toolchain { cargo, private_root: Some(root) })
    })
}

/// Where a private toolchain may live, in order of preference: the
/// `RUSTNET_TOOLCHAIN_DIR` override, else the npm package folder (when this
/// executable was installed by npm), then the user's data directory.
pub fn private_root_candidates() -> Vec<PathBuf> {
    if let Some(dir) = env::var_os(TOOLCHAIN_DIR_ENV).filter(|v| !v.is_empty()) {
        return vec![PathBuf::from(dir)];
    }
    let mut roots = Vec::new();
    if let Some(root) = env::current_exe().ok().as_deref().and_then(npm_package_toolchain_dir) {
        roots.push(root);
    }
    if let Some(dir) = user_data_dir() {
        roots.push(dir.join("rustnet").join("toolchain"));
    }
    roots
}

/// `<package>/toolchain` for an executable at `<package>/bin/rustnet` inside
/// a `node_modules` folder.
fn npm_package_toolchain_dir(exe: &Path) -> Option<PathBuf> {
    let exe = exe.canonicalize().unwrap_or_else(|_| exe.to_path_buf());
    let package = exe.parent()?.parent()?;
    package.components().any(|c| c.as_os_str() == "node_modules").then(|| package.join("toolchain"))
}

/// Finds the toolchain, installing a private one first if there is none and
/// [`NO_AUTO_INSTALL_ENV`] does not forbid it.
pub fn ensure() -> CliResult<Toolchain> {
    if let Some(toolchain) = locate() {
        return Ok(toolchain);
    }
    if auto_install_disabled() {
        return Err(CliError::new(format!(
            "the Rust toolchain (cargo) was not found. Run `rustnet sdk install`, or install Rust from \
             https://rustup.rs. ({NO_AUTO_INSTALL_ENV} is set, so rustnet did not install it automatically.)"
        )));
    }
    eprintln!(
        "Rust was not found, so rustnet is installing a private copy for itself (one time, about 100 MB to download)."
    );
    eprintln!("It changes nothing else on this machine. Set {NO_AUTO_INSTALL_ENV}=1 to turn this off.");
    install()
}

fn auto_install_disabled() -> bool {
    env::var_os(NO_AUTO_INSTALL_ENV).is_some_and(|v| !(v.is_empty() || v == "0" || v.eq_ignore_ascii_case("false")))
}

/// Installs the private stable toolchain with rustup (minimal profile plus
/// rustfmt) into the first writable candidate root, and returns it.
pub fn install() -> CliResult<Toolchain> {
    let mut failures = Vec::new();
    for root in private_root_candidates() {
        match std::fs::create_dir_all(&root).and_then(|()| probe_writable(&root)) {
            Ok(()) => return install_at(&root),
            Err(e) => failures.push(format!("{}: {e}", root.display())),
        }
    }
    Err(CliError::new(format!(
        "found nowhere to install Rust ({}). Set {TOOLCHAIN_DIR_ENV} to a writable directory.",
        if failures.is_empty() { "no home directory".to_owned() } else { failures.join("; ") }
    )))
}

fn probe_writable(dir: &Path) -> std::io::Result<()> {
    let probe = dir.join(format!(".rustnet-write-test-{}", std::process::id()));
    std::fs::write(&probe, b"")?;
    std::fs::remove_file(&probe)
}

fn install_at(root: &Path) -> CliResult<Toolchain> {
    let downloads = root.join(format!("download-{}", std::process::id()));
    std::fs::create_dir_all(&downloads)
        .map_err(|e| CliError::io(format_args!("create {}", downloads.display()), &e))?;
    let result = install_into(root, &downloads);
    let _ = std::fs::remove_dir_all(&downloads);
    result?;
    let homes = PrivateHomes::new(root);
    let cargo = homes.cargo_exe();
    if !cargo.is_file() {
        return Err(CliError::new(format!("rustup finished, but {} is missing", cargo.display())));
    }
    eprintln!("Rust is installed in {}.", root.display());
    Ok(Toolchain { cargo, private_root: Some(root.to_path_buf()) })
}

/// Removes the private toolchain(s). Returns the directories removed.
pub fn uninstall_private() -> CliResult<Vec<PathBuf>> {
    let mut removed = Vec::new();
    for root in private_root_candidates() {
        if root.exists() {
            std::fs::remove_dir_all(&root).map_err(|e| CliError::io(format_args!("remove {}", root.display()), &e))?;
            removed.push(root);
        }
    }
    Ok(removed)
}

fn install_into(root: &Path, dir: &Path) -> CliResult<()> {
    let mut args: Vec<OsString> =
        ["-y", "--no-modify-path", "--profile", "minimal", "--default-toolchain", "stable", "--component", "rustfmt"]
            .map(OsString::from)
            .to_vec();

    let installer = if cfg!(windows) {
        let arch = windows_arch()?;
        let path = dir.join("rustup-init.exe");
        download(&format!("https://static.rust-lang.org/rustup/dist/{arch}-pc-windows-msvc/rustup-init.exe"), &path)?;
        if !has_msvc_build_tools(arch) {
            // The MSVC toolchain needs Visual Studio's C++ build tools for its
            // linker. Without them, use the toolchain that ships its own.
            let host = if arch == "aarch64" { "aarch64-pc-windows-gnullvm" } else { "x86_64-pc-windows-gnu" };
            eprintln!(
                "Visual Studio C++ build tools were not found, so installing the {host} toolchain, which ships its \
                 own linker. Install the build tools and run `rustup default stable-msvc` to switch later."
            );
            args.extend([OsString::from("--default-host"), OsString::from(host)]);
        }
        let mut command = Command::new(&path);
        command.args(&args);
        command
    } else {
        let path = dir.join("rustup-init.sh");
        download("https://static.rust-lang.org/rustup/rustup-init.sh", &path)?;
        let mut command = Command::new("sh");
        command.arg(&path).args(&args);
        command
    };
    let mut installer = installer;
    let homes = PrivateHomes::new(root);
    let status = installer
        .env("RUSTUP_HOME", &homes.rustup)
        .env("CARGO_HOME", &homes.cargo)
        // rustup-init refuses to install over a toolchain it finds on PATH
        // unless told this is intended.
        .env("RUSTUP_INIT_SKIP_PATH_CHECK", "yes")
        .stdin(Stdio::null())
        // Progress goes to stderr; stdout only has rustup's advice to edit
        // PATH, which doesn't apply to a private toolchain.
        .stdout(Stdio::null())
        .status()
        .map_err(|e| CliError::io("run the rustup installer", &e))?;
    if status.success() {
        Ok(())
    } else {
        Err(CliError::new(format!(
            "the rustup installer failed ({}). Install Rust from https://rustup.rs and try again.",
            describe(status)
        )))
    }
}

fn windows_arch() -> CliResult<&'static str> {
    match env::consts::ARCH {
        "x86_64" => Ok("x86_64"),
        "aarch64" => Ok("aarch64"),
        "x86" => Ok("i686"),
        other => Err(CliError::new(format!("rustnet cannot install Rust on {other} Windows; see https://rustup.rs"))),
    }
}

/// Downloads `url` to `path` with curl (on Windows 10+ as `curl.exe` too),
/// falling back to wget, or PowerShell on Windows.
fn download(url: &str, path: &Path) -> CliResult<()> {
    eprintln!("Downloading {url}");
    let mut attempts: Vec<Command> = Vec::new();
    let mut curl = Command::new("curl");
    curl.args(["--proto", "=https", "--tlsv1.2", "--fail", "--silent", "--show-error", "--location", "--output"])
        .arg(path)
        .arg(url);
    attempts.push(curl);
    if cfg!(windows) {
        let mut powershell = Command::new("powershell");
        let script = format!(
            "$ProgressPreference='SilentlyContinue'; [Net.ServicePointManager]::SecurityProtocol = \
             [Net.SecurityProtocolType]::Tls12; Invoke-WebRequest -UseBasicParsing -Uri '{}' -OutFile '{}'",
            url.replace('\'', "''"),
            path.display().to_string().replace('\'', "''")
        );
        powershell.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &script]);
        attempts.push(powershell);
    } else {
        let mut wget = Command::new("wget");
        wget.args(["--https-only", "--quiet", "--output-document"]).arg(path).arg(url);
        attempts.push(wget);
    }

    let mut failures = Vec::new();
    for mut command in attempts {
        let program = command.get_program().to_string_lossy().into_owned();
        match command.stdin(Stdio::null()).status() {
            Ok(status) if status.success() => return Ok(()),
            Ok(status) => failures.push(format!("{program} {}", describe(status))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => failures.push(format!("{program} is not installed")),
            Err(e) => failures.push(format!("{program}: {e}")),
        }
    }
    Err(CliError::new(format!("could not download {url} ({})", failures.join("; "))))
}

/// Whether Visual Studio (or its Build Tools) with the C++ tools for `arch`
/// is installed, asked of `vswhere`, which every VS installer ships.
fn has_msvc_build_tools(arch: &str) -> bool {
    let Some(program_files) = env::var_os("ProgramFiles(x86)").or_else(|| env::var_os("ProgramFiles")) else {
        return false;
    };
    let vswhere = Path::new(&program_files).join(r"Microsoft Visual Studio\Installer\vswhere.exe");
    let component = if arch == "aarch64" {
        "Microsoft.VisualStudio.Component.VC.Tools.ARM64"
    } else {
        "Microsoft.VisualStudio.Component.VC.Tools.x86.x64"
    };
    Command::new(vswhere)
        .args(["-latest", "-products", "*", "-requires", component, "-property", "installationPath"])
        .stderr(Stdio::null())
        .output()
        .is_ok_and(|out| out.status.success() && !String::from_utf8_lossy(&out.stdout).trim().is_empty())
}

/// `$CARGO_HOME`, or `~/.cargo`, where rustup puts the user's cargo.
fn user_cargo_home() -> Option<PathBuf> {
    if let Some(home) = env::var_os("CARGO_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(home));
    }
    home_dir().map(|h| h.join(".cargo"))
}

fn home_dir() -> Option<PathBuf> {
    let home = if cfg!(windows) { env::var_os("USERPROFILE") } else { env::var_os("HOME") };
    home.filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// The per-user data directory: `%LOCALAPPDATA%`, `~/Library/Application
/// Support`, or `$XDG_DATA_HOME`/`~/.local/share`.
fn user_data_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()).map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        home_dir().map(|h| h.join("Library/Application Support"))
    } else {
        env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| home_dir().map(|h| h.join(".local/share")))
    }
}

/// Finds `program` on `PATH` (with `.exe` on Windows).
pub fn find_on_path(program: &str) -> Option<PathBuf> {
    let name = format!("{program}{EXE_SUFFIX}");
    env::split_paths(&env::var_os("PATH")?).map(|dir| dir.join(&name)).find(|p| p.is_file())
}

fn prepend_path(dir: &Path) -> OsString {
    let existing = env::var_os("PATH").unwrap_or_default();
    let paths = std::iter::once(dir.to_path_buf()).chain(env::split_paths(&existing));
    env::join_paths(paths).unwrap_or_else(|_| OsStr::new(&existing).to_os_string())
}

/// `exit code 3` / `signal 9`, for messages.
pub fn describe(status: ExitStatus) -> String {
    match exit_code(status) {
        code if code >= 128 && status.code().is_none() => format!("signal {}", code - 128),
        code => format!("exit code {code}"),
    }
}

/// The exit code to finish with after a child exited with `status`: its own
/// code, or `128 + signal` when a signal killed it (like a shell).
pub fn exit_code(status: ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        return code;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return 128 + signal;
        }
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn npm_installed_executables_keep_the_toolchain_in_their_package() {
        let package = Path::new("/usr/lib/node_modules/@rustnet/cli-linux-x64");
        assert_eq!(npm_package_toolchain_dir(&package.join("bin/rustnet")), Some(package.join("toolchain")));
        assert_eq!(npm_package_toolchain_dir(Path::new("/home/me/.cargo/bin/rustnet")), None);
    }

    #[test]
    fn private_toolchain_layout() {
        let homes = PrivateHomes::new(Path::new("root"));
        assert_eq!(homes.cargo_exe(), Path::new("root/cargo/bin").join(format!("cargo{EXE_SUFFIX}")));
        assert_eq!(homes.rustup, Path::new("root/rustup"));
        let toolchain = Toolchain { cargo: homes.cargo_exe(), private_root: Some("root".into()) };
        let command = toolchain.cargo("build");
        let envs: Vec<_> = command.get_envs().map(|(k, _)| k.to_string_lossy().into_owned()).collect();
        assert!(envs.contains(&"RUSTUP_HOME".to_owned()) && envs.contains(&"CARGO_HOME".to_owned()));
    }

    #[test]
    fn prepend_path_puts_dir_first() {
        let dir = PathBuf::from("first-dir");
        let joined = prepend_path(&dir);
        assert_eq!(env::split_paths(&joined).next(), Some(dir));
    }

    #[cfg(unix)]
    #[test]
    fn exit_code_maps_signals_like_a_shell() {
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(exit_code(ExitStatus::from_raw(3 << 8)), 3);
        assert_eq!(exit_code(ExitStatus::from_raw(9)), 137);
        assert_eq!(describe(ExitStatus::from_raw(9)), "signal 9");
        assert_eq!(describe(ExitStatus::from_raw(2 << 8)), "exit code 2");
    }
}
