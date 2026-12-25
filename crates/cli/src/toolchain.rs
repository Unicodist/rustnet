//! Finding the Rust toolchain (`cargo`), and installing a private one with
//! rustup when the machine has none, so that `npm i -g @rustnet/cli` is all
//! a clean machine needs. This plays the part of the .NET SDK that the
//! `dotnet` host finds.
//!
//! A working toolchain the user installed (on `PATH`, or in `~/.cargo`)
//! always wins and is never modified. The private toolchain lives next to
//! the `rustnet` executable inside its npm package (`<package>/toolchain/`),
//! with its own `RUSTUP_HOME` and `CARGO_HOME`, and rustup is told not to
//! touch `PATH` or shell profiles, so `npm uninstall` removes everything.
//! When that folder is not writable (a root-owned global install) or the
//! executable was not installed by npm, it goes in the user's data directory
//! instead, and `rustnet sdk uninstall` removes it.
//!
//! An install counts only once its marker file is written, so an
//! interrupted install is redone rather than used; a lock file keeps two
//! `rustnet` processes from installing into the same place at once.

use std::env;
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};

use fs4::fs_std::FileExt;

use crate::error::{CliError, CliResult};

/// Set to `1` (or any value but `0`/`false`) to stop the CLI from installing
/// Rust by itself; it then reports the missing toolchain instead.
pub const NO_AUTO_INSTALL_ENV: &str = "RUSTNET_NO_AUTO_INSTALL";

/// Overrides where the private toolchain is installed (in a
/// `rustnet-toolchain` folder inside the directory it names).
pub const TOOLCHAIN_DIR_ENV: &str = "RUSTNET_TOOLCHAIN_DIR";

const EXE_SUFFIX: &str = env::consts::EXE_SUFFIX;

/// Written into a private toolchain root once the install has finished; it
/// holds the toolchain's host triple.
const MARKER_FILE: &str = ".rustnet-toolchain";
const LOCK_FILE: &str = ".rustnet-install.lock";
const DOWNLOAD_DIR_PREFIX: &str = "download-";

/// A located Rust toolchain.
#[derive(Debug, Clone)]
pub struct Toolchain {
    cargo: PathBuf,
    /// Set when this is rustnet's private toolchain.
    private: Option<PrivateToolchain>,
}

#[derive(Debug, Clone)]
struct PrivateToolchain {
    root: PathBuf,
    host: String,
}

impl Toolchain {
    /// The path of the `cargo` executable.
    pub fn cargo_path(&self) -> &Path {
        &self.cargo
    }

    /// The root directory of the private toolchain, or `None` for the user's own.
    pub fn private_root(&self) -> Option<&Path> {
        self.private.as_ref().map(|p| p.root.as_path())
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
        if self.private.is_some() {
            command.envs(self.env_vars());
            command.env("PATH", prepend_path(&self.bin_dir()));
        }
    }

    /// The variables this toolchain's tools need set (`RUSTUP_HOME` and
    /// `CARGO_HOME` for the private toolchain; none for the user's own).
    pub fn env_vars(&self) -> Vec<(&'static str, PathBuf)> {
        match &self.private {
            Some(private) => {
                let homes = PrivateHomes::new(&private.root);
                vec![("RUSTUP_HOME", homes.rustup), ("CARGO_HOME", homes.cargo)]
            }
            None => Vec::new(),
        }
    }

    /// The folder holding `cargo` (and, for rustup installs, `rustc`), which
    /// goes first on `PATH` for this toolchain's tools.
    pub fn bin_dir(&self) -> PathBuf {
        self.cargo.parent().map_or_else(PathBuf::new, Path::to_path_buf)
    }

    /// Readies a target triple for a build. With the private toolchain, a
    /// Windows MSVC triple becomes its GNU twin when the toolchain is GNU (no
    /// Visual Studio), and the target's standard library is installed with
    /// rustup. The user's own toolchain is left alone; cargo explains a
    /// missing target there.
    pub fn prepare_target(&self, target: &str) -> CliResult<String> {
        let Some(private) = &self.private else { return Ok(target.to_owned()) };
        let target = self.target_name(target);
        if private.host.contains("-windows-gnu") && target != private.host && target.contains("-windows-") {
            return Err(CliError::new(format!(
                "building for {target} needs Visual Studio's C++ build tools, which this machine doesn't have \
                 (rustnet's Rust uses the x64 GNU toolchain instead). Install the Build Tools for Visual Studio \
                 with the C++ workload, then run `rustnet sdk uninstall` so rustnet sets Rust up again with them."
            )));
        }
        if target != private.host {
            let status = self
                .tool("rustup")
                .args(["target", "add", "--toolchain", "stable", &target])
                .stdout(Stdio::null())
                .status()
                .map_err(|e| CliError::io("run rustup", &e))?;
            if !status.success() {
                return Err(CliError::new(format!("could not install the {target} target ({})", describe(status))));
            }
        }
        Ok(target)
    }
}

impl Toolchain {
    /// The triple this toolchain builds `target` as, without installing it
    /// (see [`prepare_target`](Self::prepare_target)).
    pub fn target_name(&self, target: &str) -> String {
        match &self.private {
            Some(private) => adapt_windows_target(target, &private.host),
            None => target.to_owned(),
        }
    }
}

/// `x86_64-pc-windows-msvc` → `x86_64-pc-windows-gnu` when the host
/// toolchain is a GNU one.
fn adapt_windows_target(target: &str, host: &str) -> String {
    if !host.contains("-windows-gnu") {
        return target.to_owned();
    }
    match target.strip_suffix("-pc-windows-msvc") {
        // Arm64 Windows has only the LLVM flavour of the GNU target.
        Some("aarch64") => "aarch64-pc-windows-gnullvm".to_owned(),
        Some(arch) => format!("{arch}-pc-windows-gnu"),
        None => target.to_owned(),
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
/// location (`$CARGO_HOME`/`~/.cargo`) when it is not on `PATH` yet. A cargo
/// that doesn't run (rustup with no default toolchain) doesn't count.
pub fn locate_user() -> Option<Toolchain> {
    let cargo =
        env::var_os("CARGO").map(PathBuf::from).filter(|p| p.is_file()).or_else(|| find_on_path("cargo")).or_else(
            || Some(user_cargo_home()?.join("bin").join(format!("cargo{EXE_SUFFIX}"))).filter(|p| p.is_file()),
        )?;
    // Checked from the current folder on purpose: a rust-toolchain.toml there
    // picks the toolchain the build will use, so that is the one to check.
    let works = Command::new(&cargo)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !works {
        if locate_private().is_none() {
            eprintln!(
                "note: {} does not run (if it is rustup's, run `rustup default stable`), so rustnet uses its own \
                 copy of Rust.",
                cargo.display()
            );
        }
        return None;
    }
    Some(Toolchain { cargo, private: None })
}

/// The private toolchain, if one is completely installed.
pub fn locate_private() -> Option<Toolchain> {
    private_root_candidates().into_iter().find_map(|root| private_at(&root))
}

fn private_at(root: &Path) -> Option<Toolchain> {
    let host = std::fs::read_to_string(root.join(MARKER_FILE)).ok()?.trim().to_owned();
    let cargo = PrivateHomes::new(root).cargo_exe();
    (cargo.is_file() && !host.is_empty())
        .then(|| Toolchain { cargo, private: Some(PrivateToolchain { root: root.to_path_buf(), host }) })
}

/// Where a private toolchain may live, in order of preference: the
/// `RUSTNET_TOOLCHAIN_DIR` override, else the npm package folder (when this
/// executable was installed by npm), then the user's data directory.
pub fn private_root_candidates() -> Vec<PathBuf> {
    if let Some(dir) = env::var_os(TOOLCHAIN_DIR_ENV).filter(|v| !v.is_empty()) {
        // A folder of rustnet's own inside it, so that reinstalling or
        // uninstalling never touches anything else there.
        return vec![PathBuf::from(dir).join("rustnet-toolchain")];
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
    match locate() {
        Some(toolchain) => Ok(toolchain),
        None if auto_install_disabled() => Err(CliError::new(format!(
            "the Rust toolchain (cargo) was not found. Run `rustnet sdk install`, or install Rust from \
                 https://rustup.rs. ({NO_AUTO_INSTALL_ENV} is set, so rustnet did not install it automatically.)"
        ))),
        None => {
            eprintln!(
                "Rust was not found, so rustnet is installing a private copy for itself (one time, about 100 MB to \
                 download)."
            );
            eprintln!("It changes nothing else on this machine. Set {NO_AUTO_INSTALL_ENV}=1 to turn this off.");
            install()
        }
    }
}

impl Toolchain {
    /// Fails early, with the fix, when building with the private toolchain
    /// can't link because the system has no C linker. Call before commands
    /// that compile.
    pub fn require_linker(&self) -> CliResult<()> {
        if self.private.is_some() { check_linker() } else { Ok(()) }
    }
}

/// Rust links with the system's C linker on Linux and macOS, which the
/// private toolchain can't bring along. Fail early with the fix.
fn check_linker() -> CliResult<()> {
    if cfg!(target_os = "macos") {
        let has_tools = Command::new("xcode-select")
            .arg("-p")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !has_tools {
            return Err(CliError::new(
                "building Rust code on macOS needs Apple's Command Line Tools (for the linker). Install them with \
                 `xcode-select --install`, then run this command again.",
            ));
        }
    } else if cfg!(unix) && ["cc", "gcc", "clang"].iter().all(|cc| find_on_path(cc).is_none()) {
        return Err(CliError::new(
            "building Rust code needs a C linker (cc), and none was found. Install one with your package manager, \
             for example `sudo apt install build-essential` (Debian/Ubuntu), `sudo dnf install gcc` (Fedora) or \
             `sudo apk add build-base` (Alpine), then run this command again.",
        ));
    }
    Ok(())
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

/// Holds the install lock of a root; the OS releases it if the process dies.
struct InstallLock(File);

impl InstallLock {
    fn acquire(root: &Path) -> CliResult<Self> {
        let path = root.join(LOCK_FILE);
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(|e| CliError::io(format_args!("open {}", path.display()), &e))?;
        let locked = FileExt::try_lock_exclusive(&file).map_err(|e| CliError::io("lock the toolchain folder", &e))?;
        if !locked {
            eprintln!("Waiting for another rustnet command to finish installing Rust...");
            FileExt::lock_exclusive(&file).map_err(|e| CliError::io("lock the toolchain folder", &e))?;
        }
        Ok(Self(file))
    }
}

impl Drop for InstallLock {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.0);
    }
}

fn install_at(root: &Path) -> CliResult<Toolchain> {
    let _lock = InstallLock::acquire(root)?;
    // Another process may have finished the install while we waited.
    if let Some(toolchain) = private_at(root) {
        return Ok(toolchain);
    }
    // Clear what an interrupted install left behind.
    remove_owned_entries(root, false)?;

    let downloads = root.join(format!("{DOWNLOAD_DIR_PREFIX}{}", std::process::id()));
    std::fs::create_dir_all(&downloads)
        .map_err(|e| CliError::io(format_args!("create {}", downloads.display()), &e))?;
    let result = install_into(root, &downloads);
    let _ = std::fs::remove_dir_all(&downloads);
    result?;

    let homes = PrivateHomes::new(root);
    if !homes.cargo_exe().is_file() {
        return Err(CliError::new(format!("rustup finished, but {} is missing", homes.cargo_exe().display())));
    }
    let probe = Toolchain {
        cargo: homes.cargo_exe(),
        private: Some(PrivateToolchain { root: root.to_path_buf(), host: String::new() }),
    };
    let host = probe
        .tool("rustc")
        .arg("-vV")
        .env("RUSTUP_TOOLCHAIN", "stable")
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| {
            String::from_utf8_lossy(&out.stdout).lines().find_map(|l| l.strip_prefix("host: ").map(str::to_owned))
        })
        .ok_or_else(|| CliError::new("rustup finished, but the installed rustc does not run"))?;
    let marker = root.join(MARKER_FILE);
    std::fs::write(&marker, format!("{host}\n"))
        .map_err(|e| CliError::io(format_args!("write {}", marker.display()), &e))?;
    eprintln!("Rust is installed in {}.", root.display());
    private_at(root).ok_or_else(|| CliError::new("the private toolchain could not be found after installing it"))
}

/// Deletes what rustnet puts in a private toolchain root. Roots are always
/// folders of rustnet's own, but only known entries are deleted all the same.
/// With `including_root`, also deletes the root if that leaves it empty.
fn remove_owned_entries(root: &Path, including_root: bool) -> CliResult<bool> {
    let mut removed = false;
    let remove = |path: &Path| -> CliResult<bool> {
        let result = if path.is_dir() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) };
        match result {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(CliError::io(format_args!("remove {}", path.display()), &e)),
        }
    };
    // The marker goes first, so a half-finished removal reads as "not installed".
    removed |= remove(&root.join(MARKER_FILE))?;
    let homes = PrivateHomes::new(root);
    removed |= remove(&homes.rustup)?;
    removed |= remove(&homes.cargo)?;
    if let Ok(entries) = std::fs::read_dir(root) {
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().starts_with(DOWNLOAD_DIR_PREFIX) {
                removed |= remove(&entry.path())?;
            }
        }
    }
    if including_root {
        removed |= remove(&root.join(LOCK_FILE))?;
        // Only succeeds when nothing else is in there.
        if std::fs::remove_dir(root).is_ok() {
            removed = true;
        }
    }
    Ok(removed)
}

/// Removes the private toolchain(s). Returns the roots that held one.
pub fn uninstall_private() -> CliResult<Vec<PathBuf>> {
    let mut removed = Vec::new();
    for root in private_root_candidates() {
        if root.is_dir() && remove_owned_entries(&root, true)? {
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

    let mut installer = if cfg!(windows) {
        let arch = windows_arch()?;
        let path = dir.join("rustup-init.exe");
        download(&format!("https://static.rust-lang.org/rustup/dist/{arch}-pc-windows-msvc/rustup-init.exe"), &path)?;
        if !has_msvc_build_tools(arch) {
            // The MSVC toolchain needs Visual Studio's C++ build tools for its
            // linker. Without them, use the x64 GNU toolchain, which ships its
            // own (on Arm64 it runs under Windows' x64 emulation).
            eprintln!(
                "Visual Studio C++ build tools were not found, so installing the x86_64-pc-windows-gnu toolchain, \
                 which ships its own linker."
            );
            args.extend([OsString::from("--default-host"), OsString::from("x86_64-pc-windows-gnu")]);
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
            "the rustup installer failed ({}). Check the network connection and try again.",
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

pub fn home_dir() -> Option<PathBuf> {
    let home = if cfg!(windows) { env::var_os("USERPROFILE") } else { env::var_os("HOME") };
    home.filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// The per-user data directory: `%LOCALAPPDATA%`, `~/Library/Application
/// Support`, or `$XDG_DATA_HOME`/`~/.local/share`.
pub fn user_data_dir() -> Option<PathBuf> {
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
    env::join_paths(paths).unwrap_or(existing)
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
    fn private_toolchain_layout_and_environment() {
        let homes = PrivateHomes::new(Path::new("root"));
        assert_eq!(homes.cargo_exe(), Path::new("root/cargo/bin").join(format!("cargo{EXE_SUFFIX}")));
        assert_eq!(homes.rustup, Path::new("root/rustup"));
        let toolchain = Toolchain {
            cargo: homes.cargo_exe(),
            private: Some(PrivateToolchain { root: "root".into(), host: "x86_64-unknown-linux-gnu".into() }),
        };
        let command = toolchain.cargo("build");
        let envs: Vec<_> = command.get_envs().map(|(k, _)| k.to_string_lossy().into_owned()).collect();
        assert!(envs.contains(&"RUSTUP_HOME".to_owned()) && envs.contains(&"CARGO_HOME".to_owned()));
    }

    #[test]
    fn only_finished_installs_count() {
        let root = tempfile::tempdir().unwrap();
        let homes = PrivateHomes::new(root.path());
        std::fs::create_dir_all(homes.cargo_exe().parent().unwrap()).unwrap();
        std::fs::write(homes.cargo_exe(), "").unwrap();
        assert!(private_at(root.path()).is_none(), "no marker: an interrupted install");
        std::fs::write(root.path().join(MARKER_FILE), "x86_64-unknown-linux-gnu\n").unwrap();
        let toolchain = private_at(root.path()).unwrap();
        assert_eq!(toolchain.private.unwrap().host, "x86_64-unknown-linux-gnu");
    }

    #[test]
    fn uninstall_removes_only_what_rustnet_created() {
        let root = tempfile::tempdir().unwrap();
        let homes = PrivateHomes::new(root.path());
        std::fs::create_dir_all(homes.rustup.join("toolchains")).unwrap();
        std::fs::create_dir_all(homes.cargo.join("bin")).unwrap();
        std::fs::create_dir_all(root.path().join("download-42")).unwrap();
        std::fs::write(root.path().join(MARKER_FILE), "host\n").unwrap();
        std::fs::write(root.path().join(LOCK_FILE), "").unwrap();
        std::fs::write(root.path().join("users-notes.txt"), "keep me").unwrap();

        assert!(remove_owned_entries(root.path(), true).unwrap());
        let left: Vec<String> = std::fs::read_dir(root.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, ["users-notes.txt"]);

        std::fs::remove_file(root.path().join("users-notes.txt")).unwrap();
        let path = root.path().to_path_buf();
        std::fs::write(path.join(MARKER_FILE), "host\n").unwrap();
        assert!(remove_owned_entries(&path, true).unwrap());
        assert!(!path.exists(), "an emptied root is removed");
    }

    #[test]
    fn the_install_lock_is_exclusive() {
        let root = tempfile::tempdir().unwrap();
        let held = InstallLock::acquire(root.path()).unwrap();
        let other = OpenOptions::new().write(true).open(root.path().join(LOCK_FILE)).unwrap();
        assert!(!FileExt::try_lock_exclusive(&other).unwrap());
        drop(held);
        assert!(FileExt::try_lock_exclusive(&other).unwrap());
    }

    #[test]
    fn windows_msvc_targets_follow_a_gnu_host() {
        assert_eq!(adapt_windows_target("x86_64-pc-windows-msvc", "x86_64-pc-windows-gnu"), "x86_64-pc-windows-gnu");
        assert_eq!(
            adapt_windows_target("aarch64-pc-windows-msvc", "x86_64-pc-windows-gnu"),
            "aarch64-pc-windows-gnullvm"
        );
        assert_eq!(adapt_windows_target("i686-pc-windows-msvc", "x86_64-pc-windows-gnu"), "i686-pc-windows-gnu");
        assert_eq!(adapt_windows_target("x86_64-pc-windows-msvc", "x86_64-pc-windows-msvc"), "x86_64-pc-windows-msvc");
        assert_eq!(
            adapt_windows_target("x86_64-unknown-linux-gnu", "x86_64-pc-windows-gnu"),
            "x86_64-unknown-linux-gnu"
        );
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
