//! `rustnet new`: creates a project from a template, like `dotnet new`.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use clap::Args;

use crate::error::{CliError, CliResult};
use crate::toolchain;

/// The git repository new projects take rustnet from (the `rustnet` crate
/// name on crates.io belongs to an unrelated project).
pub const RUSTNET_GIT: &str = "https://github.com/Unicodist/rustnet";

/// The rustnet commit a release build pins new projects to, set by the
/// release workflow. Development builds follow the default branch.
pub const RUSTNET_REV: Option<&str> = option_env!("RUSTNET_TEMPLATE_REV");

/// A project template.
pub struct Template {
    pub name: &'static str,
    pub short_name: &'static str,
    pub tags: &'static str,
    /// The `rustnet` features the template's project turns on.
    pub features: &'static [&'static str],
    pub files: &'static [(&'static str, &'static str)],
}

/// The built-in templates.
///
/// Their manifests are stored as `Cargo.toml.template`: cargo parses every
/// `Cargo.toml` in a git dependency, and would print errors about the
/// placeholders whenever a new project first downloads rustnet.
pub const TEMPLATES: &[Template] = &[
    Template {
        name: "Console App",
        short_name: "console",
        tags: "Common/Console",
        features: &[],
        files: &[
            ("Cargo.toml", include_str!("../templates/console/Cargo.toml.template")),
            ("src/main.rs", include_str!("../templates/console/src/main.rs")),
            (".gitignore", include_str!("../templates/console/gitignore")),
        ],
    },
    Template {
        name: "Class Library",
        short_name: "classlib",
        tags: "Common/Library",
        features: &[],
        files: &[
            ("Cargo.toml", include_str!("../templates/classlib/Cargo.toml.template")),
            ("src/lib.rs", include_str!("../templates/classlib/src/lib.rs")),
            (".gitignore", include_str!("../templates/classlib/gitignore")),
        ],
    },
    Template {
        name: "Worker Service",
        short_name: "worker",
        tags: "Common/Worker/Service",
        features: &["hosting"],
        files: &[
            ("Cargo.toml", include_str!("../templates/worker/Cargo.toml.template")),
            ("src/main.rs", include_str!("../templates/worker/src/main.rs")),
            ("src/worker.rs", include_str!("../templates/worker/src/worker.rs")),
            ("appsettings.json", include_str!("../templates/worker/appsettings.json")),
            ("appsettings.Development.json", include_str!("../templates/worker/appsettings.Development.json")),
            (".gitignore", include_str!("../templates/worker/gitignore")),
        ],
    },
    Template {
        name: "ASP.NET Core Empty",
        short_name: "web",
        tags: "Web/Empty",
        features: &["aspnetcore"],
        files: &[
            ("Cargo.toml", include_str!("../templates/web/Cargo.toml.template")),
            ("src/main.rs", include_str!("../templates/web/src/main.rs")),
            ("appsettings.json", include_str!("../templates/web/appsettings.json")),
            ("appsettings.Development.json", include_str!("../templates/web/appsettings.Development.json")),
            (".gitignore", include_str!("../templates/web/gitignore")),
        ],
    },
    Template {
        name: "ASP.NET Core Web API",
        short_name: "webapi",
        tags: "Web/Web API/API/Service",
        features: &["aspnetcore"],
        files: &[
            ("Cargo.toml", include_str!("../templates/webapi/Cargo.toml.template")),
            ("src/main.rs", include_str!("../templates/webapi/src/main.rs")),
            ("appsettings.json", include_str!("../templates/webapi/appsettings.json")),
            ("appsettings.Development.json", include_str!("../templates/webapi/appsettings.Development.json")),
            (".gitignore", include_str!("../templates/webapi/gitignore")),
        ],
    },
    Template {
        name: "Desktop App",
        short_name: "desktop",
        tags: "Desktop/Web View",
        features: &["desktop"],
        files: &[
            ("Cargo.toml", include_str!("../templates/desktop/Cargo.toml.template")),
            ("src/main.rs", include_str!("../templates/desktop/src/main.rs")),
            ("wwwroot/index.html", include_str!("../templates/desktop/wwwroot/index.html")),
            ("wwwroot/app.js", include_str!("../templates/desktop/wwwroot/app.js")),
            ("wwwroot/styles.css", include_str!("../templates/desktop/wwwroot/styles.css")),
            ("appsettings.json", include_str!("../templates/desktop/appsettings.json")),
            ("appsettings.Development.json", include_str!("../templates/desktop/appsettings.Development.json")),
            (".gitignore", include_str!("../templates/desktop/gitignore")),
        ],
    },
    Template {
        name: "gitignore file",
        short_name: "gitignore",
        tags: "Config",
        features: &[],
        files: &[(".gitignore", include_str!("../templates/console/gitignore"))],
    },
];

/// `rustnet new <TEMPLATE>`
#[derive(Debug, Args)]
#[command(after_help = "Run `rustnet new list` to see the templates.")]
pub struct NewArgs {
    /// The template to create: console, classlib, worker, web, webapi, desktop or gitignore; `list` shows them all.
    #[arg(value_name = "TEMPLATE")]
    pub template: Option<String>,

    /// The name of the project. Defaults to the name of the output directory.
    #[arg(short, long)]
    pub name: Option<String>,

    /// Where to create the project. Defaults to ./<NAME>, or the current directory without --name.
    #[arg(short, long, value_name = "DIRECTORY")]
    pub output: Option<PathBuf>,

    /// Overwrite files that already exist.
    #[arg(long)]
    pub force: bool,

    /// Don't restore (download) packages after creating the project.
    #[arg(long)]
    pub no_restore: bool,

    /// Reference rustnet from this local checkout (the repository root or crates/rustnet) instead of git.
    #[arg(long, value_name = "PATH")]
    pub rustnet_path: Option<PathBuf>,
}

pub fn run(args: &NewArgs) -> CliResult {
    let Some(short_name) = args.template.as_deref().filter(|t| *t != "list") else {
        print!("{}", template_table());
        return Ok(0);
    };
    let template = TEMPLATES.iter().find(|t| t.short_name.eq_ignore_ascii_case(short_name)).ok_or_else(|| {
        CliError::new(format!("no template named '{short_name}'. Run `rustnet new list` to see the templates."))
    })?;

    let cwd = std::env::current_dir().map_err(|e| CliError::io("read the current directory", &e))?;
    let output = match (&args.output, &args.name) {
        (Some(output), _) => cwd.join(output),
        (None, Some(name)) => cwd.join(name),
        (None, None) => cwd.clone(),
    };
    let is_project = template.files.iter().any(|(path, _)| *path == "Cargo.toml");
    // Item templates (gitignore) don't use the name, so don't require a valid one.
    let (package, dependency) = if is_project {
        let display_name = match &args.name {
            Some(name) => name.clone(),
            None => output
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .ok_or_else(|| CliError::new("could not work out a project name; pass --name"))?,
        };
        let dependency = rustnet_dependency(args.rustnet_path.as_deref(), &cwd)?;
        (package_name(&display_name)?, with_features(&dependency, template.features))
    } else {
        (String::new(), String::new())
    };

    let files: Vec<(PathBuf, String)> = template
        .files
        .iter()
        .map(|(path, contents)| (output.join(path), render(contents, &package, &dependency)))
        .collect();
    if !args.force {
        let existing: Vec<String> =
            files.iter().filter(|(path, _)| path.exists()).map(|(path, _)| format!("  {}", path.display())).collect();
        if !existing.is_empty() {
            return Err(CliError::new(format!(
                "creating this template would overwrite these files:\n{}\nRerun with --force to overwrite them.",
                existing.join("\n")
            )));
        }
    }
    for (path, contents) in &files {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| CliError::io(format_args!("create {}", parent.display()), &e))?;
        }
        std::fs::write(path, contents).map_err(|e| CliError::io(format_args!("write {}", path.display()), &e))?;
    }
    println!("The template \"{}\" was created successfully.", template.name);

    let manifest = output.join("Cargo.toml");
    if args.no_restore || !is_project {
        return Ok(0);
    }
    println!();
    println!("Restoring {}:", manifest.display());
    let toolchain = toolchain::ensure()?;
    let mut fetch = toolchain.cargo("fetch");
    fetch.arg("--manifest-path").arg(&manifest);
    let status = fetch.status().map_err(|e| CliError::io("run cargo fetch", &e))?;
    if status.success() {
        println!("Restore succeeded.");
    } else {
        eprintln!("Restore failed. The project was created; run `rustnet restore` to try again.");
    }
    Ok(toolchain::exit_code(status))
}

/// The `rustnet new list` table.
pub fn template_table() -> String {
    let header = ("Template Name", "Short Name", "Language", "Tags");
    let w0 = TEMPLATES.iter().map(|t| t.name.len()).chain([header.0.len()]).max().unwrap_or(0);
    let w1 = TEMPLATES.iter().map(|t| t.short_name.len()).chain([header.1.len()]).max().unwrap_or(0);
    let w2 = header.2.len();
    let w3 = TEMPLATES.iter().map(|t| t.tags.len()).chain([header.3.len()]).max().unwrap_or(0);
    let mut out = String::from("These templates matched your input:\n\n");
    let _ = writeln!(out, "{:w0$}  {:w1$}  {:w2$}  {}", header.0, header.1, header.2, header.3);
    let _ = writeln!(out, "{}  {}  {}  {}", "-".repeat(w0), "-".repeat(w1), "-".repeat(w2), "-".repeat(w3));
    for t in TEMPLATES {
        let _ = writeln!(out, "{:w0$}  {:w1$}  {:w2$}  {}", t.name, t.short_name, "[Rust]", t.tags);
    }
    out
}

fn render(contents: &str, package: &str, dependency: &str) -> String {
    // Templates are embedded as checked out; a Windows checkout with
    // core.autocrlf has CRLF endings, but generated files are always LF.
    contents
        .replace("\r\n", "\n")
        .replace("{{name}}", package)
        .replace("{{crate_name}}", &package.replace('-', "_"))
        .replace("{{rustnet_dependency}}", dependency)
}

/// The `rustnet = { ... }` line for the template's `Cargo.toml`.
pub fn rustnet_dependency(local: Option<&Path>, cwd: &Path) -> CliResult<String> {
    rustnet_dependency_with(local, cwd, RUSTNET_REV)
}

fn rustnet_dependency_with(local: Option<&Path>, cwd: &Path, rev: Option<&str>) -> CliResult<String> {
    if let Some(local) = local {
        let mut path = cwd.join(local);
        if path.join("crates/rustnet/Cargo.toml").is_file() {
            path = path.join("crates/rustnet");
        }
        if !path.join("Cargo.toml").is_file() {
            return Err(CliError::new(format!(
                "--rustnet-path: '{}' is not a rustnet checkout (no crates/rustnet/Cargo.toml)",
                local.display()
            )));
        }
        let path = std::path::absolute(&path).map_err(|e| CliError::io("resolve --rustnet-path", &e))?;
        // Forward slashes work on every platform and keep the TOML readable.
        let path = path.to_string_lossy().replace('\\', "/");
        return Ok(format!("rustnet = {{ path = {} }}", toml_string(&path)));
    }
    Ok(match rev {
        Some(rev) => format!("rustnet = {{ git = {}, rev = {} }}", toml_string(RUSTNET_GIT), toml_string(rev)),
        None => format!("rustnet = {{ git = {} }}", toml_string(RUSTNET_GIT)),
    })
}

/// Adds `features = [...]` to a `rustnet = { ... }` dependency line.
fn with_features(dependency: &str, features: &[&str]) -> String {
    match dependency.strip_suffix(" }") {
        Some(table) if !features.is_empty() => {
            let features: Vec<String> = features.iter().map(|f| toml_string(f)).collect();
            format!("{table}, features = [{}] }}", features.join(", "))
        }
        _ => dependency.to_owned(),
    }
}

/// A TOML basic string literal.
pub fn toml_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04X}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Turns a .NET-style project name (`MyApp`, `Contoso.Orders.Api`) into a
/// cargo package name (`my-app`, `contoso-orders-api`).
pub fn package_name(name: &str) -> CliResult<String> {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::with_capacity(name.len() + 4);
    for (i, &c) in chars.iter().enumerate() {
        if c.is_ascii_alphanumeric() {
            let prev = i.checked_sub(1).map(|j| chars[j]);
            let next = chars.get(i + 1).copied();
            let boundary = c.is_ascii_uppercase()
                && prev.is_some_and(|p| {
                    p.is_ascii_lowercase()
                        || p.is_ascii_digit()
                        || (p.is_ascii_uppercase() && next.is_some_and(|n| n.is_ascii_lowercase()))
                });
            if boundary && !out.is_empty() && !out.ends_with('-') {
                out.push('-');
            }
            out.push(c.to_ascii_lowercase());
        } else if c == '_' && !out.is_empty() && !out.ends_with(['-', '_']) {
            out.push('_');
        } else if !out.is_empty() && !out.ends_with(['-', '_']) {
            out.push('-');
        }
    }
    let out = out.trim_end_matches(['-', '_']).to_owned();

    if !out.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return Err(CliError::new(format!("'{name}' is not a valid project name: it must start with a letter (A-Z)")));
    }
    let snake = out.replace('-', "_");
    if RESERVED.contains(&snake.as_str()) {
        return Err(CliError::new(format!(
            "'{name}' is not a valid project name: `{snake}` is a Rust keyword or a reserved crate name"
        )));
    }
    Ok(out)
}

/// Names cargo refuses (or that break builds) as package names.
const RESERVED: &[&str] = &[
    "abstract",
    "as",
    "async",
    "await",
    "become",
    "box",
    "break",
    "const",
    "continue",
    "crate",
    "do",
    "dyn",
    "else",
    "enum",
    "extern",
    "false",
    "final",
    "fn",
    "for",
    "gen",
    "if",
    "impl",
    "in",
    "let",
    "loop",
    "macro",
    "match",
    "mod",
    "move",
    "mut",
    "override",
    "priv",
    "pub",
    "ref",
    "return",
    "self",
    "static",
    "struct",
    "super",
    "trait",
    "true",
    "try",
    "type",
    "typeof",
    "unsafe",
    "unsized",
    "use",
    "virtual",
    "where",
    "while",
    "yield",
    "alloc",
    "core",
    "proc_macro",
    "std",
    "test",
    "build",
    "deps",
    "examples",
    "incremental",
    "rustnet",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dotnet_names_become_package_names() {
        assert_eq!(package_name("MyApp").unwrap(), "my-app");
        assert_eq!(package_name("Contoso.Orders.Api").unwrap(), "contoso-orders-api");
        assert_eq!(package_name("HTTPServer").unwrap(), "http-server");
        assert_eq!(package_name("my_app").unwrap(), "my_app");
        assert_eq!(package_name("hello world!").unwrap(), "hello-world");
        assert_eq!(package_name("App2Go").unwrap(), "app2-go");
        assert_eq!(package_name("already-kebab").unwrap(), "already-kebab");
        assert!(package_name("1st").is_err());
        assert!(package_name("Test").is_err());
        assert!(package_name("fn").is_err());
        assert!(package_name("...").is_err());
        assert!(package_name("Rustnet").is_err());
    }

    #[test]
    fn dependency_lines() {
        let cwd = std::env::current_dir().unwrap();
        assert_eq!(
            rustnet_dependency_with(None, &cwd, None).unwrap(),
            r#"rustnet = { git = "https://github.com/Unicodist/rustnet" }"#
        );
        assert_eq!(
            rustnet_dependency_with(None, &cwd, Some("abc123")).unwrap(),
            r#"rustnet = { git = "https://github.com/Unicodist/rustnet", rev = "abc123" }"#
        );
        // The repository root resolves to the umbrella crate.
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let line = rustnet_dependency_with(Some(&root), &cwd, None).unwrap();
        assert!(line.starts_with("rustnet = { path = \"") && line.ends_with("crates/rustnet\" }"), "{line}");
        assert!(rustnet_dependency_with(Some(Path::new("/definitely/not/here")), &cwd, None).is_err());
    }

    #[test]
    fn template_features_extend_the_dependency_line() {
        assert_eq!(
            with_features(r#"rustnet = { git = "x" }"#, &["hosting"]),
            r#"rustnet = { git = "x", features = ["hosting"] }"#
        );
        assert_eq!(with_features(r#"rustnet = { git = "x" }"#, &[]), r#"rustnet = { git = "x" }"#);
        for t in TEMPLATES {
            for feature in t.features {
                assert!(
                    crate::packages::DOTNET_PACKAGES.iter().any(|(_, f)| f == feature),
                    "{} turns on unknown feature {feature}",
                    t.short_name
                );
            }
        }
    }

    #[test]
    fn toml_strings_are_escaped() {
        assert_eq!(toml_string(r#"C:\a "b""#), r#""C:\\a \"b\"""#);
        assert_eq!(toml_string("x\u{1}"), "\"x\\u0001\"");
    }

    #[test]
    fn template_table_lists_every_template() {
        let table = template_table();
        for t in TEMPLATES {
            assert!(table.contains(t.short_name) && table.contains(t.name));
        }
    }

    #[test]
    fn templates_render_every_placeholder() {
        for t in TEMPLATES {
            for (path, contents) in t.files {
                let rendered = render(contents, "my-app", "rustnet = { path = \"x\" }");
                assert!(!rendered.contains("{{"), "{} {path} has an unknown placeholder", t.short_name);
                assert!(!rendered.contains('\r'), "{} {path} has CRLF line endings", t.short_name);
            }
        }
    }
}
