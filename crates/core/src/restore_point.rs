//! A System Restore point before Debloat & Optimize (PLAN.md 5.5).

use serde::Deserialize;

use crate::error::{Error, Result};
use crate::job::{ItemKind, Preview, PreviewItem, Step, StepContext, StepReport};
use crate::process;

pub const DESCRIPTION: &str = "NewGame+ before optimizing";

/// What [`create`] did.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Created {
    /// False when Windows skipped it because one was made in the last
    /// 24 hours; that one is the restore point then.
    pub created: bool,
    /// "2026-11-29 18:02" of the newest restore point.
    pub latest: String,
}

impl Created {
    pub fn describe(&self) -> String {
        if self.created {
            format!("Restore point created ({})", self.latest)
        } else if self.latest.is_empty() {
            "No restore point was made".into()
        } else {
            format!(
                "Windows makes one restore point a day; the one from {} is used",
                self.latest
            )
        }
    }
}

/// Turns System Restore on for the Windows drive (if it's off), then makes a
/// restore point. Needs admin; runs in the elevated helper.
pub fn create(description: &str) -> Result<Created> {
    let script = format!(
        "$ErrorActionPreference = 'Stop'
         Enable-ComputerRestore -Drive \"$env:SystemDrive\\\"
         $before = Get-ComputerRestorePoint | Sort-Object SequenceNumber | Select-Object -Last 1
         Checkpoint-Computer -Description {desc} -RestorePointType MODIFY_SETTINGS -WarningAction SilentlyContinue
         $after = Get-ComputerRestorePoint | Sort-Object SequenceNumber | Select-Object -Last 1
         $new = [bool]($after -and (-not $before -or $after.SequenceNumber -ne $before.SequenceNumber))
         $when = ''
         if ($after) {{ $when = $after.ConvertToDateTime($after.CreationTime).ToString('yyyy-MM-dd HH:mm') }}
         [pscustomobject]@{{ created = $new; latest = $when }} | ConvertTo-Json -Compress",
        desc = process::ps_quote(description)
    );
    let out = process::powershell(&script)?;
    serde_json::from_str(out.stdout.trim()).map_err(|_| Error::Command {
        program: "Checkpoint-Computer".into(),
        message: process::first_line(&out.stderr)
            .unwrap_or("could not create a restore point")
            .into(),
    })
}

/// First step of Debloat & Optimize. If it fails, the rest of the job is
/// skipped, so nothing changes without a way back.
#[derive(Debug, Default)]
pub struct RestorePointStep;

impl Step for RestorePointStep {
    fn title(&self) -> String {
        "Create a restore point".into()
    }

    fn stops_job_on_failure(&self) -> bool {
        true
    }

    fn preview(&mut self) -> Result<Preview> {
        Ok(Preview {
            summary: "A System Restore point first, so Windows can go back".into(),
            items: vec![
                PreviewItem::new(
                    ItemKind::Add,
                    "Restore point",
                    format!(
                        "\"{DESCRIPTION}\" · System Restore is turned on for {} if it's off",
                        crate::paths::windows_drive()
                    ),
                )
                .admin(true),
            ],
        })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        ctx.progress(0.1, "Creating a restore point (this can take a minute)…");
        let summary = if crate::elevate::is_elevated() {
            create(DESCRIPTION)?.describe()
        } else {
            let journal = crate::tweaks::Journal::default_path()?;
            let action = crate::elevate::Action::CreateRestorePoint {
                description: DESCRIPTION.into(),
            };
            let result = crate::elevate::run_elevated(vec![action], &journal)?;
            let r = result
                .results
                .into_iter()
                .next()
                .ok_or_else(|| Error::msg("the admin step returned nothing"))?;
            if !r.ok {
                return Err(Error::msg(format!(
                    "No restore point: {}. Nothing else was changed.",
                    r.message
                )));
            }
            r.message
        };
        ctx.log(&summary);
        ctx.progress(1.0, "Done");
        Ok(StepReport::new(summary))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptions() {
        let c = Created {
            created: false,
            latest: "2026-11-29 18:02".into(),
        };
        assert!(c.describe().contains("from 2026-11-29 18:02"));
        let parsed: Created =
            serde_json::from_str(r#"{"created":true,"latest":"2026-11-29 18:02"}"#).unwrap();
        assert!(parsed.created);
    }
}
