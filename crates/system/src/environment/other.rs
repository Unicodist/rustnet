//! Targets that are neither Unix nor Windows (WebAssembly in the browser
//! and WASI), following `Environment.Browser.cs`.

use std::collections::HashMap;

use super::{ProcessCpuUsage, SpecialFolder, SpecialFolderOption, expand_percent, vars};
use crate::{Exception, ExceptionKind, OperatingSystem, PlatformID, Result, Version};

pub(super) const NEW_LINE: &str = "\n";

pub(super) fn processor_count() -> i32 {
    std::thread::available_parallelism().map_or(1, |n| i32::try_from(n.get()).unwrap_or(i32::MAX))
}

pub(super) fn is_privileged_process() -> bool {
    false
}

pub(super) fn get_variable(variable: &str) -> Option<String> {
    vars::get(variable)
}

pub(super) fn set_variable(variable: &str, value: Option<&str>) -> Result<()> {
    vars::set(variable, value);
    Ok(())
}

pub(super) fn variables() -> HashMap<String, String> {
    vars::all()
}

pub(super) fn registry_get(_variable: &str, _machine: bool) -> Option<String> {
    None
}

pub(super) fn registry_set(_variable: &str, _value: Option<&str>, _machine: bool) -> Result<()> {
    Ok(())
}

pub(super) fn registry_variables(_machine: bool) -> HashMap<String, String> {
    HashMap::new()
}

pub(super) fn command_line_args() -> Vec<String> {
    std::env::args_os().map(|a| a.to_string_lossy().into_owned()).collect()
}

pub(super) fn expand_environment_variables(name: &str) -> String {
    expand_percent(name, vars::get)
}

pub(super) fn folder_path(_folder: SpecialFolder, _option: SpecialFolderOption) -> Result<String> {
    Ok(String::new())
}

/// The browser has no process id; .NET reports 42.
pub(super) fn process_id() -> i32 {
    42
}

pub(super) fn process_path() -> Option<String> {
    None
}

pub(super) fn is_64bit_os_when_32bit_process() -> bool {
    false
}

pub(super) fn os_version() -> OperatingSystem {
    OperatingSystem::new(PlatformID::Other, Version::from_parts(1, 0, 0, 0))
}

pub(super) fn system_page_size() -> i32 {
    65536
}

/// No clock is reachable without JavaScript bindings, so this is `0`.
pub(super) fn tick_count64() -> i64 {
    0
}

pub(super) fn machine_name() -> Result<String> {
    Ok("localhost".to_owned())
}

pub(super) fn user_name() -> String {
    "Browser".to_owned()
}

pub(super) fn user_domain_name() -> Result<String> {
    machine_name()
}

pub(super) fn user_interactive() -> bool {
    true
}

pub(super) fn system_directory() -> String {
    String::new()
}

pub(super) fn logical_drives() -> Result<Vec<String>> {
    Err(Exception::with_default_message(ExceptionKind::PlatformNotSupportedException))
}

pub(super) fn working_set() -> i64 {
    0
}

pub(super) fn cpu_usage() -> ProcessCpuUsage {
    ProcessCpuUsage::default()
}
