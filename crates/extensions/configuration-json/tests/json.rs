use rustnet_extensions_configuration::*;
use rustnet_extensions_configuration_file_extensions::{FileConfigurationExtensions, FileConfigurationSource};
use rustnet_extensions_configuration_json::JsonConfigurationExtensions;
use rustnet_system::{ExceptionKind, Result};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("rustnet-json-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn write(&self, file: &str, content: &str) {
        std::fs::write(self.0.join(file), content).unwrap();
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn layered_files() -> Result<()> {
    let dir = TempDir::new("layers");
    dir.write("appsettings.json", r#"{ "A": "base", "B": { "C": 1 } }"#);
    dir.write("appsettings.Production.json", r#"{ "a": "prod" }"#);
    let c = ConfigurationBuilder::new()
        .set_base_path(&dir.0)
        .add_json_file("appsettings.json")
        .add_json_file_with("appsettings.Production.json", true, false)
        .build()?;
    assert_eq!(c.get("A").as_deref(), Some("prod"));
    assert_eq!(c.get("b:c").as_deref(), Some("1"));
    assert_eq!(
        format!("{:?}", c.providers()[1]),
        "JsonConfigurationProvider for 'appsettings.Production.json' (Optional)"
    );
    Ok(())
}

#[test]
fn missing_required_file() {
    let dir = TempDir::new("missing");
    let err = ConfigurationBuilder::new().set_base_path(&dir.0).add_json_file("nope.json").build().unwrap_err();
    assert!(err.is(&ExceptionKind::FileNotFoundException));
    assert!(err.message().starts_with("The configuration file 'nope.json' was not found and is not optional."));
    assert!(
        ConfigurationBuilder::new().set_base_path(&dir.0).add_json_file_with("nope.json", true, false).build().is_ok()
    );
}

#[test]
fn invalid_json_names_the_file() {
    let dir = TempDir::new("invalid");
    dir.write("bad.json", "{ \"a\": }");
    let err = ConfigurationBuilder::new().set_base_path(&dir.0).add_json_file("bad.json").build().unwrap_err();
    assert_eq!(err.kind().full_name(), "System.IO.InvalidDataException");
    assert!(err.message().starts_with("Failed to load configuration from file '"), "{}", err.message());
    assert_eq!(err.inner_exception().unwrap().message(), "Could not parse the JSON file.");
}

#[test]
fn load_exception_can_be_ignored() -> Result<()> {
    let dir = TempDir::new("ignore");
    dir.write("bad.json", "nonsense");
    let seen = Arc::new(AtomicBool::new(false));
    let s = seen.clone();
    let mut file = FileConfigurationSource::new("bad.json");
    file.on_load_exception = Some(Arc::new(move |ctx| {
        s.store(true, Ordering::SeqCst);
        assert!(ctx.provider.contains("bad.json"));
        ctx.ignore = true;
    }));
    let c = ConfigurationBuilder::new().set_base_path(&dir.0).add_json_source(file).build()?;
    assert!(seen.load(Ordering::SeqCst));
    assert!(!c.exists());
    Ok(())
}

#[test]
fn json_stream() -> Result<()> {
    let c = ConfigurationBuilder::new().add_json_stream(&br#"{"X":{"Y":[1,2]}}"#[..])?.build()?;
    assert_eq!(c.get("x:y:1").as_deref(), Some("2"));
    Ok(())
}

fn wait_for(mut f: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

#[test]
fn reload_on_change() -> Result<()> {
    let dir = TempDir::new("reload");
    dir.write("app.json", r#"{ "Value": "one" }"#);
    let c = ConfigurationBuilder::new().set_base_path(&dir.0).add_json_file_with("app.json", false, true).build()?;
    assert_eq!(c.get("Value").as_deref(), Some("one"));
    let token = c.get_reload_token();

    // A different length guarantees the change is seen even with coarse mtimes.
    dir.write("app.json", r#"{ "Value": "second" }"#);
    assert!(wait_for(|| c.get("Value").as_deref() == Some("second")), "file change was not picked up");
    assert!(token.has_changed());

    // A broken edit keeps the last good values.
    dir.write("app.json", "{ broken");
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(c.get("Value").as_deref(), Some("second"));

    // Deleting the file empties it.
    std::fs::remove_file(dir.0.join("app.json")).unwrap();
    assert!(wait_for(|| c.get("Value").is_none()), "deletion was not picked up");
    Ok(())
}
