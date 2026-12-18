//! `report.json`: the outcome of one run.

use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// Result of one scenario.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// Exited 0.
    Pass,
    /// Failed, timed out, or could not start.
    Fail,
    /// Failed and is listed under a feature's `failing`.
    KnownFailing,
    /// A needed secret is not set.
    Skipped,
}

impl Outcome {
    /// The name used in `report.json` and on the terminal.
    pub fn name(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::KnownFailing => "known_failing",
            Self::Skipped => "skipped",
        }
    }
}

/// One line of the report.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenarioResult {
    /// Scenario id.
    pub id: String,
    /// Result.
    pub result: Outcome,
    /// Wall time.
    pub seconds: f64,
    /// Why it did not pass.
    pub error: Option<String>,
}

/// The whole report.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Report {
    /// Project name.
    pub project: String,
    /// Lab name.
    pub lab: String,
    /// Commit of the project, or "unknown".
    pub commit: String,
    /// Run id.
    pub run_id: String,
    /// Start time, RFC 3339 UTC.
    pub started_at: String,
    /// One entry per scenario.
    pub results: Vec<ScenarioResult>,
}

impl Report {
    /// True when any scenario failed.
    pub fn failed(&self) -> bool {
        self.results.iter().any(|r| r.result == Outcome::Fail)
    }

    /// One terminal line per scenario.
    pub fn lines(&self) -> Vec<String> {
        self.results
            .iter()
            .map(|r| {
                format!(
                    "{:<13} {} {:.1}s {}",
                    r.result.name(),
                    r.id,
                    r.seconds,
                    r.error.as_deref().unwrap_or("")
                )
                .trim_end()
                .to_string()
            })
            .collect()
    }

    /// A Markdown table for `$GITHUB_STEP_SUMMARY`.
    pub fn markdown(&self) -> String {
        let mut s = format!(
            "### {} / {} @ {}\n\n| Result | Scenario | Seconds | Error |\n|---|---|---|---|\n",
            self.project,
            self.lab,
            self.commit.get(..12).unwrap_or(&self.commit)
        );
        for r in &self.results {
            let err = r
                .error
                .as_deref()
                .unwrap_or("")
                .replace('|', "\\|")
                .replace('\n', " ");
            s.push_str(&format!(
                "| {} | {} | {:.1} | {} |\n",
                r.result.name(),
                r.id,
                r.seconds,
                err
            ));
        }
        s
    }

    /// Write `report.json` into `dir`.
    pub fn write(&self, dir: &Path) -> Result<()> {
        let path = dir.join("report.json");
        std::fs::write(&path, serde_json::to_string_pretty(self)?)
            .with_context(|| path.display().to_string())
    }

    /// Read `report.json` from `dir`.
    pub fn read(dir: &Path) -> Result<Self> {
        let path = dir.join("report.json");
        let text = std::fs::read_to_string(&path).with_context(|| path.display().to_string())?;
        Ok(serde_json::from_str(&text)?)
    }
}

/// RFC 3339 UTC time for a Unix timestamp.
pub fn rfc3339(secs: u64) -> String {
    let days = i64::try_from(secs / 86_400).unwrap_or(0);
    let rem = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc3339_known_dates() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(1_709_210_096), "2024-02-29T12:34:56Z");
    }
}
