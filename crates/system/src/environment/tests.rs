use super::*;
use crate::{ExceptionKind, PlatformID};

#[test]
fn set_get_and_delete_round_trip() {
    let name = "RUSTNET_ENV_TEST_ROUND_TRIP";
    assert_eq!(Environment::get_environment_variable(name), None);
    Environment::set_environment_variable(name, Some("value 1")).unwrap();
    assert_eq!(Environment::get_environment_variable(name).as_deref(), Some("value 1"));
    assert_eq!(Environment::get_environment_variables().get(name).map(String::as_str), Some("value 1"));
    Environment::set_environment_variable(name, Some("")).unwrap();
    assert_eq!(Environment::get_environment_variable(name).as_deref(), Some(""));
    Environment::set_environment_variable(name, None).unwrap();
    assert_eq!(Environment::get_environment_variable(name), None);
    assert!(!Environment::get_environment_variables().contains_key(name));
    // Deleting a missing variable is not an error.
    Environment::set_environment_variable(name, None).unwrap();
}

#[test]
fn process_target_is_the_default() {
    let name = "RUSTNET_ENV_TEST_TARGET";
    Environment::set_environment_variable_with_target(name, Some("x"), EnvironmentVariableTarget::Process).unwrap();
    assert_eq!(
        Environment::get_environment_variable_with_target(name, EnvironmentVariableTarget::Process).as_deref(),
        Some("x")
    );
    assert!(Environment::get_environment_variables_with_target(EnvironmentVariableTarget::Process).contains_key(name));
    Environment::set_environment_variable(name, None).unwrap();
}

#[cfg(not(windows))]
#[test]
fn registry_targets_are_empty_outside_windows() {
    let name = "RUSTNET_ENV_TEST_REGISTRY";
    Environment::set_environment_variable_with_target(name, Some("x"), EnvironmentVariableTarget::User).unwrap();
    assert_eq!(Environment::get_environment_variable_with_target(name, EnvironmentVariableTarget::User), None);
    assert!(Environment::get_environment_variables_with_target(EnvironmentVariableTarget::Machine).is_empty());
    assert_eq!(Environment::get_environment_variable(name), None);
}

#[cfg(not(windows))]
#[test]
fn values_and_names_are_cut_at_nul() {
    let name = "RUSTNET_ENV_TEST_NUL";
    Environment::set_environment_variable(&format!("{name}\0ignored"), Some("before\0after")).unwrap();
    assert_eq!(Environment::get_environment_variable(name).as_deref(), Some("before"));
    assert_eq!(Environment::get_environment_variable(&format!("{name}\0x")).as_deref(), Some("before"));
    Environment::set_environment_variable(name, None).unwrap();
}

#[test]
fn invalid_names_are_rejected() {
    let check = |name: &str, message: &str| {
        let e = Environment::set_environment_variable(name, Some("v")).unwrap_err();
        assert_eq!(e.kind(), &ExceptionKind::ArgumentException);
        assert_eq!(e.param_name(), Some("variable"));
        assert_eq!(e.message(), format!("{message} (Parameter 'variable')"));
    };
    check("", "The value cannot be an empty string.");
    check("\0abc", "The first char in the string is the null character.");
    check("A=B", "Environment variable name cannot contain equal character.");
    assert!(Environment::set_environment_variable_with_target("A=B", None, EnvironmentVariableTarget::User).is_err());
}

#[test]
fn expand_percent_matches_dotnet() {
    let lookup = |k: &str| (k == "X").then(|| "1".to_owned());
    let cases = [
        ("%X%", "1"),
        ("%X%%X%", "11"),
        ("%%X%", "%1"),
        ("%X", "%X"),
        ("a%b%c", "a%b%c"),
        ("%Y%X%", "%Y1"),
        ("50% off %X%", "50% off 1"),
        ("%a b%X%", "%a b1"),
        ("%", "%"),
        ("%%", "%%"),
        ("é%X%ü", "é1ü"),
        ("no percent", "no percent"),
    ];
    for (input, expected) in cases {
        assert_eq!(expand_percent(input, lookup), expected, "{input}");
    }
}

#[test]
fn expand_environment_variables_uses_the_process_environment() {
    let name = "RUSTNET_ENV_TEST_EXPAND";
    Environment::set_environment_variable(name, Some("v")).unwrap();
    assert_eq!(Environment::expand_environment_variables(&format!("[%{name}%]")), "[v]");
    assert_eq!(Environment::expand_environment_variables("%RUSTNET_ENV_TEST_UNSET%"), "%RUSTNET_ENV_TEST_UNSET%");
    assert_eq!(Environment::expand_environment_variables(""), "");
    Environment::set_environment_variable(name, None).unwrap();
}

#[test]
fn parse_release_matches_find_and_parse_next_number() {
    assert_eq!(parse_release("6.8.0-1012-azure"), [6, 8, 0, 1012]);
    assert_eq!(parse_release("5.15.153.1-microsoft-standard-WSL2"), [5, 15, 153, 1]);
    assert_eq!(parse_release("14.5"), [14, 5, 0, 0]);
    assert_eq!(parse_release(""), [0, 0, 0, 0]);
    assert_eq!(parse_release("v"), [0, 0, 0, 0]);
    // Overflow yields int.MaxValue and resumes at the digit that overflowed.
    assert_eq!(parse_release("99999999999.1"), [i32::MAX, 99, 1, 0]);
}

#[test]
fn paste_arguments() {
    let args = |a: &[&str]| a.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    assert_eq!(
        paste::paste(&args(&["prog", "a b", "c\"d", r"e\", r#"f\"g"#, ""]), false),
        r#"prog "a b" "c\"d" e\ "f\\\"g" """#
    );
    assert_eq!(paste::paste(&args(&[r"a\\b", r"tail\ "]), false), r#"a\\b "tail\ ""#);
    assert_eq!(paste::paste(&args(&["has space\\"]), false), r#""has space\\""#);
    // argv[0] rules: quoted only for white space, backslashes left alone.
    assert_eq!(paste::paste(&args(&[r"C:\Program Files\app.exe", "x y"]), true), r#""C:\Program Files\app.exe" "x y""#);
    assert_eq!(paste::paste(&args(&["", "x"]), true), r#""" x"#);
    assert_eq!(paste::paste(&[], true), "");
}

#[test]
fn command_line_reflects_the_arguments() {
    let args = Environment::get_command_line_args();
    assert!(!args.is_empty());
    assert!(!Environment::command_line().is_empty());
}

#[test]
fn special_folder_values_match_csidl() {
    assert_eq!(SpecialFolder::MyDocuments, SpecialFolder::Personal);
    assert_eq!(SpecialFolder::ApplicationData as i32, 0x1a);
    assert_eq!(SpecialFolder::Desktop as i32, 0);
    assert_eq!(SpecialFolder::Windows as i32, 0x24);
    assert_eq!(SpecialFolderOption::Create as i32, 0x8000);
    assert_eq!(SpecialFolderOption::DoNotVerify as i32, 0x4000);
    assert_eq!(SpecialFolder::MyDocuments.to_string(), "Personal");
    assert_eq!(EnvironmentVariableTarget::Machine.to_string(), "Machine");
    let mut seen = std::collections::HashSet::new();
    assert!(SpecialFolder::ALL.iter().all(|f| seen.insert(*f as i32)));
    // Every folder resolves without panicking.
    for folder in SpecialFolder::ALL {
        let _ = Environment::get_folder_path(folder);
        let _ = Environment::get_folder_path_with_option(folder, SpecialFolderOption::DoNotVerify).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn unix_folder_paths() {
    let home =
        Environment::get_folder_path_with_option(SpecialFolder::UserProfile, SpecialFolderOption::DoNotVerify).unwrap();
    assert!(home.starts_with('/'));
    if let Some(env_home) = std::env::var("HOME").ok().filter(|h| !h.is_empty()) {
        assert_eq!(home, env_home);
    }
    assert_eq!(
        Environment::get_folder_path_with_option(
            SpecialFolder::CommonApplicationData,
            SpecialFolderOption::DoNotVerify
        )
        .unwrap(),
        "/usr/share"
    );
    // A folder with no meaning on Unix is empty.
    assert_eq!(Environment::get_folder_path(SpecialFolder::Cookies), "");

    // The XDG variable wins when absolute; None/DoNotVerify/Create differ on a missing folder.
    let dir = std::env::temp_dir().join(format!("rustnet-env-templates-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let dir_str = dir.to_string_lossy().into_owned();
    Environment::set_environment_variable("XDG_TEMPLATES_DIR", Some(&dir_str)).unwrap();
    assert_eq!(Environment::get_folder_path(SpecialFolder::Templates), "");
    assert_eq!(
        Environment::get_folder_path_with_option(SpecialFolder::Templates, SpecialFolderOption::DoNotVerify).unwrap(),
        dir_str
    );
    assert!(!dir.exists());
    assert_eq!(
        Environment::get_folder_path_with_option(SpecialFolder::Templates, SpecialFolderOption::Create).unwrap(),
        dir_str
    );
    assert!(dir.is_dir());
    assert_eq!(Environment::get_folder_path(SpecialFolder::Templates), dir_str);
    Environment::set_environment_variable("XDG_TEMPLATES_DIR", None).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn user_dirs_file_parsing() {
    let content = "# comment\n\
        XDG_DESKTOP_DIR=\"$HOME/Desk top\"\n\
        XDG_MUSIC_DIR=\"/abs/Music\"\n\
        XDG_VIDEOS_DIR=\"relative\"\n\
        \t XDG_PICTURES_DIR =  \"$HOME/P\"\n\
        XDG_DOCUMENTS_DIR=\"\"\n\
        XDG_TEMPLATES_DIRX=\"/wrong\"\n\
        XDG_TEMPLATES_DIR=\"/right\"\n";
    let parse = |key| unix::parse_user_dirs(content, "/home/u", key);
    assert_eq!(parse("XDG_DESKTOP_DIR").as_deref(), Some("/home/u/Desk top"));
    assert_eq!(parse("XDG_MUSIC_DIR").as_deref(), Some("/abs/Music"));
    assert_eq!(parse("XDG_VIDEOS_DIR"), None);
    assert_eq!(parse("XDG_PICTURES_DIR").as_deref(), Some("/home/u/P"));
    assert_eq!(parse("XDG_DOCUMENTS_DIR"), None);
    // `StartsWith(key)` matches the longer key too, but its next char is not '='.
    assert_eq!(parse("XDG_TEMPLATES_DIR").as_deref(), Some("/right"));
    assert_eq!(parse("XDG_PUBLICSHARE_DIR"), None);
}

#[test]
fn current_directory() {
    let cwd = Environment::current_directory().unwrap();
    assert_eq!(cwd, std::env::current_dir().unwrap().to_string_lossy());
    let e = Environment::set_current_directory("").unwrap_err();
    assert_eq!(e.kind(), &ExceptionKind::ArgumentException);
    let missing = std::env::temp_dir().join("rustnet-env-missing-dir/nested");
    let missing = missing.to_string_lossy();
    let e = Environment::set_current_directory(&missing).unwrap_err();
    assert_eq!(e.kind(), &ExceptionKind::DirectoryNotFoundException);
    assert_eq!(e.message(), format!("Could not find a part of the path '{missing}'."));
    assert_eq!(Environment::current_directory().unwrap(), cwd);
}

#[test]
fn process_information() {
    assert_eq!(Environment::process_id(), std::process::id() as i32);
    let path = Environment::process_path().expect("process path");
    assert!(std::path::Path::new(path).is_file());
    assert!(Environment::processor_count() >= 1);
    assert_eq!(Environment::is_64bit_process(), cfg!(target_pointer_width = "64"));
    assert!(Environment::is_64bit_operating_system() || !Environment::is_64bit_process());
    let page = Environment::system_page_size();
    assert!(page >= 4096 && (page & (page - 1)) == 0, "{page}");
    assert_eq!(Environment::new_line(), if cfg!(windows) { "\r\n" } else { "\n" });
    assert_eq!(Environment::NEW_LINE, Environment::new_line());
    assert!(!Environment::has_shutdown_started());
    let _ = Environment::is_privileged_process();
    let _ = Environment::user_interactive();
    let trace = Environment::stack_trace();
    assert!(trace.contains("process_information") || cfg!(not(debug_assertions)), "{trace}");
}

/// The first stack trace of a process names its functions even while another
/// thread loads and unloads DLLs. Each attempt needs a new process, so the test
/// runs itself.
#[cfg(all(windows, target_env = "msvc", debug_assertions))]
#[test]
fn stack_trace_while_modules_load() {
    use std::sync::atomic::AtomicBool;
    use windows_sys::Win32::Foundation::FreeLibrary;
    use windows_sys::Win32::System::LibraryLoader::LoadLibraryW;

    const CHILD: &str = "RUSTNET_STACK_TRACE_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let exe = std::env::current_exe().unwrap();
        for _ in 0..40 {
            let child = std::process::Command::new(&exe)
                .args(["--exact", "environment::tests::stack_trace_while_modules_load"])
                .env(CHILD, "1")
                .output()
                .unwrap();
            assert!(child.status.success(), "{}", String::from_utf8_lossy(&child.stdout));
        }
        return;
    }
    static STARTED: AtomicBool = AtomicBool::new(false);
    static DONE: AtomicBool = AtomicBool::new(false);
    let loader = std::thread::spawn(|| {
        let names = ["winhttp.dll", "dnsapi.dll", "version.dll", "wtsapi32.dll"].map(windows::wide);
        while !DONE.load(Ordering::Relaxed) {
            for name in &names {
                // SAFETY: name is NUL-terminated, and nothing of the library is used after it is freed.
                unsafe {
                    let library = LoadLibraryW(name.as_ptr());
                    assert!(!library.is_null());
                    FreeLibrary(library);
                }
            }
            STARTED.store(true, Ordering::Relaxed);
        }
    });
    while !STARTED.load(Ordering::Relaxed) {
        std::thread::yield_now();
    }
    let trace = Environment::stack_trace();
    DONE.store(true, Ordering::Relaxed);
    loader.join().unwrap();
    assert!(trace.contains("stack_trace_while_modules_load"), "{trace}");
}

#[test]
fn tick_count_is_monotonic() {
    let a = Environment::tick_count64();
    let b = Environment::tick_count64();
    assert!(a > 0 && b >= a);
    assert_eq!(Environment::tick_count(), Environment::tick_count64() as i32);
}

#[test]
fn user_and_machine() {
    let machine = Environment::machine_name().unwrap();
    assert!(!machine.is_empty());
    if !cfg!(windows) {
        assert!(!machine.contains('.'));
        assert_eq!(Environment::user_domain_name().unwrap(), machine);
    }
    assert!(!Environment::user_name().is_empty());
}

#[test]
fn resource_usage() {
    let usage = Environment::cpu_usage();
    assert_eq!(usage.total_time().ticks(), usage.user_time().ticks() + usage.privileged_time().ticks());
    if cfg!(any(target_os = "linux", windows, target_os = "macos")) {
        assert!(Environment::working_set() > 0);
    }
    let drives = Environment::get_logical_drives().unwrap();
    assert!(!drives.is_empty());
    if cfg!(unix) {
        assert!(drives.iter().any(|d| d == "/"), "{drives:?}");
    }
}

#[test]
fn os_version_matches_platform() {
    let os = Environment::os_version();
    let expected = if cfg!(windows) { PlatformID::Win32NT } else { PlatformID::Unix };
    assert_eq!(os.platform(), expected);
    assert!(os.version().major() > 0, "{os}");
    assert!(os.version_string().starts_with(if cfg!(windows) { "Microsoft Windows NT " } else { "Unix " }));
    assert_eq!(OperatingSystem::is_linux(), cfg!(target_os = "linux"));
    assert_eq!(OperatingSystem::is_windows(), cfg!(windows));
    assert_eq!(OperatingSystem::is_mac_os(), cfg!(target_os = "macos"));
    let name = if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macOS"
    } else {
        "Linux"
    };
    assert!(OperatingSystem::is_os_platform(name));
    assert!(!OperatingSystem::is_os_platform("Browser"));
    let v = os.version();
    assert!(OperatingSystem::is_os_platform_version_at_least(name, v.major(), v.minor(), 0, 0));
    assert!(!OperatingSystem::is_os_platform_version_at_least(name, v.major() + 1, 0, 0, 0));
}

#[test]
fn managed_thread_ids_are_per_thread() {
    let mine = Environment::current_managed_thread_id();
    assert!(mine > 0);
    assert_eq!(Environment::current_managed_thread_id(), mine);
    let other = std::thread::spawn(Environment::current_managed_thread_id).join().unwrap();
    assert_ne!(other, mine);
}

#[test]
fn version_and_exit_code() {
    assert_eq!(Environment::version().to_string(), env!("CARGO_PKG_VERSION"));
    let before = Environment::exit_code();
    Environment::set_exit_code(3);
    assert_eq!(Environment::exit_code(), 3);
    Environment::set_exit_code(before);
}

#[cfg(windows)]
#[test]
fn windows_specifics() {
    // Names are case-insensitive and the change is visible to std.
    Environment::set_environment_variable("RUSTNET_ENV_TEST_CASE", Some("v")).unwrap();
    assert_eq!(Environment::get_environment_variable("rustnet_env_test_case").as_deref(), Some("v"));
    assert_eq!(std::env::var("RUSTNET_ENV_TEST_CASE").as_deref(), Ok("v"));
    Environment::set_environment_variable("RUSTNET_ENV_TEST_CASE", None).unwrap();

    let windir = Environment::get_folder_path(SpecialFolder::Windows);
    assert!(!windir.is_empty());
    assert_eq!(Environment::expand_environment_variables("%SystemRoot%").to_lowercase(), windir.to_lowercase());
    assert!(Environment::system_directory().to_lowercase().starts_with(&windir.to_lowercase()));
    assert_eq!(Environment::get_folder_path(SpecialFolder::System), Environment::system_directory());
    assert!(Environment::get_logical_drives().unwrap().iter().all(|d| d.len() == 3 && d.ends_with(":\\")));

    // User-scope registry round trip.
    let name = "RUSTNET_ENV_TEST_USER";
    let user = EnvironmentVariableTarget::User;
    Environment::set_environment_variable_with_target(name, Some("from registry"), user).unwrap();
    assert_eq!(Environment::get_environment_variable_with_target(name, user).as_deref(), Some("from registry"));
    assert!(Environment::get_environment_variables_with_target(user).contains_key(name));
    Environment::set_environment_variable_with_target(name, None, user).unwrap();
    assert_eq!(Environment::get_environment_variable_with_target(name, user), None);
    let long = "N".repeat(255);
    assert!(Environment::set_environment_variable_with_target(&long, Some("x"), user).is_err());
}
