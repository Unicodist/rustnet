//! `HealthReport`.

use crate::HealthStatus;
use rustnet_system::{Exception, TimeSpan};
use serde::ser::SerializeMap;
use serde::{Serialize, Serializer};
use serde_json::Value;
use std::collections::BTreeMap;

/// `HealthReport`: the results of a set of checks.
///
/// It serializes to JSON as `status`, `totalDuration` and `entries` by name,
/// for `response.write_as_json_async(&report)`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthReport {
    status: HealthStatus,
    #[serde(serialize_with = "duration")]
    total_duration: TimeSpan,
    #[serde(serialize_with = "by_name")]
    entries: Vec<(String, HealthReportEntry)>,
}

/// `HealthReportEntry`: the result of one check.
#[derive(Debug, Clone, Serialize)]
pub struct HealthReportEntry {
    /// `Status`
    pub status: HealthStatus,
    /// `Description`: the check's own, or the message of its error.
    pub description: Option<String>,
    /// `Duration`: how long the check took.
    #[serde(serialize_with = "duration")]
    pub duration: TimeSpan,
    /// `Exception`
    #[serde(skip)]
    pub exception: Option<Exception>,
    /// `Data`
    pub data: BTreeMap<String, Value>,
    /// `Tags`: those of the registration.
    pub tags: Vec<String>,
}

impl HealthReport {
    /// `new HealthReport(entries, totalDuration)`
    pub fn new(entries: Vec<(String, HealthReportEntry)>, total_duration: TimeSpan) -> Self {
        let status = entries.iter().map(|(_, entry)| entry.status).min().unwrap_or(HealthStatus::Healthy);
        Self { status, total_duration, entries }
    }

    /// `Status`: the worst status of the entries; `Healthy` without any.
    pub fn status(&self) -> HealthStatus {
        self.status
    }

    /// `TotalDuration`: how long the checks took together. They run at the
    /// same time.
    pub fn total_duration(&self) -> TimeSpan {
        self.total_duration
    }

    /// `Entries`: the names and results, in the order the checks were added.
    pub fn entries(&self) -> &[(String, HealthReportEntry)] {
        &self.entries
    }

    /// `Entries[name]`, ignoring case.
    pub fn get(&self, name: &str) -> Option<&HealthReportEntry> {
        self.entries.iter().find(|(n, _)| crate::service::fold(n) == crate::service::fold(name)).map(|(_, entry)| entry)
    }
}

fn duration<S: Serializer>(duration: &TimeSpan, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_str(duration)
}

fn by_name<S: Serializer>(entries: &[(String, HealthReportEntry)], serializer: S) -> Result<S::Ok, S::Error> {
    let mut map = serializer.serialize_map(Some(entries.len()))?;
    for (name, entry) in entries {
        map.serialize_entry(name, entry)?;
    }
    map.end()
}
