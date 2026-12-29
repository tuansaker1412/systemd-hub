//! Journal log reader for a unit.
//!
//! Uses `journalctl` for log reading (allowed by the MVP spec when the
//! native journal API is not practical).

use anyhow::{bail, Context, Result};
use tokio::process::Command;

use crate::models::{UnitId, UnitScope};

/// A single log line from the journal.
#[derive(Debug, Clone)]
pub struct LogEntry {
    pub line: String,
}

pub struct JournalService;

impl JournalService {
    /// Fetch the most recent `lines` log entries for `unit`.
    pub async fn fetch_logs(unit: &UnitId, lines: u32) -> Result<Vec<LogEntry>> {
        if unit.name.is_empty() {
            bail!("unit name is empty");
        }

        let output = Command::new("journalctl")
            .args(journal_args(unit, lines))
            .output()
            .await
            .context("failed to spawn journalctl")?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            // journalctl returns non-zero when no entries; treat as empty.
            if stderr.contains("No entries") || output.stdout.is_empty() {
                return Ok(Vec::new());
            }
            bail!("journalctl failed: {}", stderr.trim());
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(stdout
            .lines()
            .filter(|l| !l.is_empty())
            .map(|l| LogEntry {
                line: l.to_string(),
            })
            .collect())
    }

    /// Search filter: case-insensitive substring match.
    pub fn filter_entries(entries: &[LogEntry], query: &str) -> Vec<LogEntry> {
        if query.is_empty() {
            return entries.to_vec();
        }
        let q = query.to_lowercase();
        entries
            .iter()
            .filter(|e| e.line.to_lowercase().contains(&q))
            .cloned()
            .collect()
    }
}

fn journal_args(unit: &UnitId, lines: u32) -> Vec<String> {
    let unit_flag = match unit.scope {
        UnitScope::System => "-u",
        UnitScope::User => "--user-unit",
    };
    vec![
        unit_flag.into(),
        unit.name.clone(),
        "--no-pager".into(),
        "-n".into(),
        lines.to_string(),
        "--output=short-iso".into(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn journal_args_select_unit_by_scope() {
        let mut unit = UnitId {
            scope: UnitScope::System,
            name: "dbus.service".into(),
        };
        assert_eq!(journal_args(&unit, 50)[..2], ["-u", "dbus.service"]);
        unit.scope = UnitScope::User;
        assert_eq!(
            journal_args(&unit, 50)[..2],
            ["--user-unit", "dbus.service"]
        );
    }
}
