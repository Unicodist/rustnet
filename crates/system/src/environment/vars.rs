//! The managed environment-variable store used outside Windows, ported from
//! `Environment.Variables.Unix.cs`.
//!
//! Until the first write (or full enumeration) reads go to the real process
//! environment. From then on a private copy is the source of truth, so the
//! process `environ` is never mutated (`setenv` races with every `getenv` in
//! the process, which is why `std::env::set_var` is `unsafe`).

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

/// `GetSystemEnvironmentVariables`: entries without `'='`, with an empty
/// name, or not valid UTF-8 are skipped (.NET also skips names it cannot
/// add, and decodes invalid UTF-8 lossily; Rust strings cannot round-trip
/// such entries).
fn system_variables() -> HashMap<String, String> {
    let mut map = HashMap::new();
    for (key, value) in std::env::vars_os() {
        if let (Ok(key), Some(value)) = (key.into_string(), value.to_str()) {
            if !key.is_empty() {
                map.entry(key).or_insert_with(|| value.to_owned());
            }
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
            std::env::var_os(variable).map(|v| v.to_string_lossy().into_owned())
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
    cached().clone()
}
