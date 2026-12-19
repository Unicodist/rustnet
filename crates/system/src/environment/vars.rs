//! The managed environment-variable store used outside Windows, ported from
//! `Environment.Variables.Unix.cs`.
//!
//! Until the first write, reads (and enumerations) go to the real process
//! environment, so changes other Rust code makes with `std::env::set_var`
//! stay visible. The first write takes a private copy that is the source of
//! truth from then on, so the process `environ` is never mutated (`setenv`
//! races with every `getenv` in the process, which is why
//! `std::env::set_var` is `unsafe`). .NET also takes the copy on the first
//! enumeration; deferring it to the first write keeps interop with the Rust
//! ecosystem (dotenv loaders, tests) without changing any .NET-visible result.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, OnceLock};

static ENVIRONMENT: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();

fn trim_at_nul(value: &str) -> &str {
    match value.find('\0') {
        Some(i) => &value[..i],
        None => value,
    }
}

fn cached() -> MutexGuard<'static, HashMap<String, String>> {
    let map = ENVIRONMENT.get_or_init(|| Mutex::new(system_variables()));
    // The map holds plain strings, so a panic while it was locked cannot have
    // left it inconsistent.
    map.lock().unwrap_or_else(|e| e.into_inner())
}

/// `GetSystemEnvironmentVariables`: names and values are decoded lossily
/// (invalid UTF-8 becomes U+FFFD), as .NET does; entries with an empty name
/// are skipped and the first of duplicate names wins.
fn system_variables() -> HashMap<String, String> {
    let mut map = HashMap::new();
    for (key, value) in std::env::vars_os() {
        let key = key.to_string_lossy();
        if !key.is_empty() && !map.contains_key(key.as_ref()) {
            map.insert(key.into_owned(), value.to_string_lossy().into_owned());
        }
    }
    map
}

pub(crate) fn get(variable: &str) -> Option<String> {
    match ENVIRONMENT.get() {
        None => {
            let variable = trim_at_nul(variable);
            if variable.is_empty() || variable.contains('=') {
                return None;
            }
            match std::env::var_os(variable) {
                Some(value) => Some(value.to_string_lossy().into_owned()),
                // A name that is not valid UTF-8 is listed with U+FFFD by
                // `all()`; find it the same way so lookup and enumeration agree.
                None if variable.contains('\u{FFFD}') => system_variables().remove(variable),
                None => None,
            }
        }
        Some(_) => cached().get(trim_at_nul(variable)).cloned(),
    }
}

/// `SetEnvironmentVariableCore`: `None` deletes the variable; an empty value
/// is stored as an empty value (the .NET 9+ behaviour).
pub(crate) fn set(variable: &str, value: Option<&str>) {
    let variable = trim_at_nul(variable);
    let value = value.map(trim_at_nul);
    let mut map = cached();
    match value {
        None => {
            map.remove(variable);
        }
        Some(value) => match map.get_mut(variable) {
            Some(existing) => value.clone_into(existing),
            None => {
                map.insert(variable.to_owned(), value.to_owned());
            }
        },
    }
}

pub(crate) fn all() -> HashMap<String, String> {
    match ENVIRONMENT.get() {
        None => system_variables(),
        Some(_) => cached().clone(),
    }
}
