use rustnet_extensions_file_providers::*;
use rustnet_system::ExceptionKind;
use std::fs;
use std::io::Read;
use std::sync::Arc;

fn site() -> (tempfile::TempDir, PhysicalFileProvider) {
    let outer = tempfile::tempdir().unwrap();
    let root = outer.path().join("root");
    fs::create_dir_all(root.join("css/deep")).unwrap();
    fs::create_dir(root.join(".well-known")).unwrap();
    fs::write(outer.path().join("secret.txt"), "secret").unwrap();
    fs::write(root.join("index.html"), "<p>hi").unwrap();
    fs::write(root.join(".env"), "KEY=1").unwrap();
    fs::write(root.join("css/site.css"), "p{}").unwrap();
    fs::write(root.join(".well-known/token"), "t").unwrap();
    let provider = PhysicalFileProvider::new(&root).unwrap();
    (outer, provider)
}

fn names(contents: &dyn IDirectoryContents) -> Vec<String> {
    let mut names: Vec<_> = contents.files().iter().map(|file| file.name().to_owned()).collect();
    names.sort();
    names
}

#[test]
fn finds_files() {
    let (_dir, files) = site();
    for path in ["index.html", "/index.html", "//index.html", "/./index.html", "/css/../index.html"] {
        let file = files.get_file_info(path);
        assert!(file.exists(), "{path}");
        assert_eq!((file.name(), file.length(), file.is_directory()), ("index.html", 5, false));
        assert_eq!(file.physical_path().unwrap(), files.root().join("index.html"));
    }
    let file = files.get_file_info("/css/site.css");
    let mut text = String::new();
    file.create_read_stream().unwrap().read_to_string(&mut text).unwrap();
    assert_eq!(text, "p{}");
    let age = rustnet_system::DateTimeOffset::utc_now().subtract_offset(file.last_modified());
    assert!(age.total_seconds().abs() < 60.0, "{age}");
}

#[test]
fn stays_in_the_root() {
    let (_dir, files) = site();
    for path in [
        "",
        "/",
        "/css",
        "/css/",
        "/index.html/",
        "/missing",
        "../secret.txt",
        "/../secret.txt",
        "/css/../../secret.txt",
        "/../root/index.html",
        "/index.html\0",
        "/.env",
    ] {
        let file = files.get_file_info(path);
        assert!(!file.exists(), "{path:?}");
        assert!(file.create_read_stream().err().unwrap().is(&ExceptionKind::FileNotFoundException));
    }
    // An absolute path is looked up under the root.
    let secret = files.root().parent().unwrap().join("secret.txt");
    assert!(!files.get_file_info(secret.to_str().unwrap()).exists());
    for path in ["..", "/css/../..", "/missing", "/index.html"] {
        assert!(!files.get_directory_contents(path).exists(), "{path}");
    }
    if cfg!(windows) {
        assert!(files.get_file_info(r"css\site.css").exists());
        for path in [r"..\secret.txt", r"/css\..\..\secret.txt", "/index.html::$DATA", "/index.html.", "/nul"] {
            assert!(!files.get_file_info(path).exists(), "{path}");
        }
    }
}

#[test]
fn filters_apply_to_the_last_name() {
    let (_dir, files) = site();
    assert!(files.get_file_info("/.well-known/token").exists());
    assert_eq!(names(&*files.get_directory_contents("/")), ["css", "index.html"]);
    let all = PhysicalFileProvider::with_filters(files.root(), ExclusionFilters::NONE).unwrap();
    assert!(all.get_file_info("/.env").exists());
    assert_eq!(names(&*all.get_directory_contents("")), [".env", ".well-known", "css", "index.html"]);
}

#[cfg(unix)]
#[test]
fn links_are_followed_and_special_files_are_not_files() {
    let (dir, files) = site();
    std::os::unix::fs::symlink(dir.path().join("secret.txt"), files.root().join("link.txt")).unwrap();
    std::os::unix::fs::symlink("/dev/zero", files.root().join("zero.txt")).unwrap();
    assert_eq!(files.get_file_info("/link.txt").length(), 6);
    assert!(!files.get_file_info("/zero.txt").exists());
}

#[test]
fn the_root_must_be_an_absolute_directory() {
    let (dir, _) = site();
    let error = PhysicalFileProvider::new("relative").unwrap_err();
    assert!(error.message().starts_with("The path must be absolute."), "{error}");
    let error = PhysicalFileProvider::new(dir.path().join("missing")).unwrap_err();
    assert!(error.is(&ExceptionKind::DirectoryNotFoundException));
}

#[test]
fn composite_prefers_the_first_provider() {
    let (_first, first) = site();
    let (_second, second) = site();
    fs::write(second.root().join("index.html"), "other text").unwrap();
    fs::write(second.root().join("extra.txt"), "x").unwrap();
    let files = CompositeFileProvider::new([
        Arc::new(NullFileProvider) as Arc<dyn IFileProvider>,
        Arc::new(first),
        Arc::new(second),
    ]);
    assert_eq!(files.get_file_info("/index.html").length(), 5);
    assert!(files.get_file_info("/extra.txt").exists());
    assert!(!files.get_file_info("/missing").exists());
    assert_eq!(names(&*files.get_directory_contents("/")), ["css", "extra.txt", "index.html"]);
    assert!(!files.get_directory_contents("/missing").exists());
}
