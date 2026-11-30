//! Running admin-only actions. NewGame+ runs as the normal user; when some
//! steps need admin rights it starts itself once more, elevated, with a job
//! file (`ngplus.exe run-elevated <job.toml>`), waits, and reads the
//! results back. Windows shows its usual UAC prompt for that.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::host::Host;
use crate::tweaks::{self, Journal};

/// Something to do with admin rights.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Action {
    ApplyTweak {
        id: String,
    },
    UndoTweak {
        id: String,
    },
    /// Turns System Restore on for the Windows drive if needed, then makes a
    /// restore point.
    CreateRestorePoint {
        description: String,
    },
    /// Removes the provisioned copy of an app (see [`crate::debloat`]).
    RemoveProvisionedApp {
        id: String,
    },
    /// A PC Health fix (see [`crate::health`]). The message is the undo
    /// record, as JSON.
    HealthFix {
        fix: crate::health::Fix,
    },
    HealthUndo {
        undo: crate::health::Undo,
    },
}

impl Action {
    pub fn describe(&self) -> String {
        match self {
            Action::ApplyTweak { id } => format!("apply {id}"),
            Action::UndoTweak { id } => format!("undo {id}"),
            Action::CreateRestorePoint { .. } => "create a restore point".into(),
            Action::RemoveProvisionedApp { id } => format!("remove {id} for new users"),
            Action::HealthFix { fix } => fix.describe(),
            Action::HealthUndo { .. } => "undo a PC Health change".into(),
        }
    }
}

/// The job file handed to the elevated process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ElevatedJob {
    /// Undo journal of the user who started the job.
    pub journal: PathBuf,
    /// Where the elevated process writes its results.
    pub result: PathBuf,
    pub actions: Vec<Action>,
    /// SID of the user who started the job. If Windows elevates a different
    /// account (a standard user typing an admin's password), HKCU in the
    /// elevated process is that admin's, so settings for the user's own
    /// account are refused instead of landing in the wrong account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_sid: Option<String>,
}

const OTHER_ACCOUNT: &str = "Windows gave admin rights to a different account, so this setting \
     for your account wasn't changed. Run NewGame+ from an account that is an administrator.";

/// The SID of the account this process runs as.
pub fn current_user_sid() -> Option<String> {
    let mut cmd = crate::process::command("whoami");
    cmd.args(["/user", "/fo", "csv", "/nh"]);
    let out = crate::process::run(cmd).ok()?;
    parse_whoami_sid(&out.stdout)
}

fn parse_whoami_sid(csv: &str) -> Option<String> {
    // "desktop\\name","S-1-5-21-..."
    let sid = csv.trim().rsplit(',').next()?.trim().trim_matches('"');
    sid.starts_with("S-1-").then(|| sid.to_string())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionResult {
    pub action: String,
    pub ok: bool,
    #[serde(default)]
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ElevatedResult {
    pub results: Vec<ActionResult>,
}

/// Whether this process has admin rights (high integrity level).
pub fn is_elevated() -> bool {
    let mut cmd = crate::process::command("whoami");
    cmd.arg("/groups");
    crate::process::run(cmd)
        .map(|o| o.stdout.contains("S-1-16-12288") || o.stdout.contains("S-1-16-16384"))
        .unwrap_or(false)
}

/// Does the actions. Used by the elevated process, and by tests with a fake
/// registry.
pub fn perform(host: &mut Host, job: &ElevatedJob) -> Result<ElevatedResult> {
    let other_account = match &job.user_sid {
        Some(sid) => current_user_sid().is_some_and(|me| !me.eq_ignore_ascii_case(sid)),
        None => false,
    };
    perform_as(host, job, other_account)
}

/// [`perform`], told whether the elevated account differs from the user's.
fn perform_as(host: &mut Host, job: &ElevatedJob, other_account: bool) -> Result<ElevatedResult> {
    let mut journal = Journal::load(&job.journal)?;
    let mut out = ElevatedResult::default();
    for action in &job.actions {
        let result: Result<String> = match action {
            Action::ApplyTweak { id } => match tweaks::find(id) {
                Some(t) if other_account && t.touches_current_user() => {
                    Err(Error::msg(OTHER_ACCOUNT))
                }
                Some(t) => tweaks::apply(host, &mut journal, t).map(|_| String::new()),
                None => Err(Error::msg(format!("unknown setting {id}"))),
            },
            Action::UndoTweak { id }
                if other_account
                    && journal
                        .applied
                        .iter()
                        .any(|a| &a.id == id && a.touches_current_user()) =>
            {
                Err(Error::msg(OTHER_ACCOUNT))
            }
            Action::UndoTweak { id } => tweaks::undo(host, &mut journal, id).and_then(|found| {
                if found {
                    Ok(String::new())
                } else {
                    Err(Error::msg(format!("{id} isn't in the undo list")))
                }
            }),
            Action::CreateRestorePoint { description } => {
                crate::restore_point::create(description).map(|c| c.describe())
            }
            Action::RemoveProvisionedApp { id } => {
                if crate::debloat::catalog().is_protected(id) {
                    Err(Error::msg(format!("{id} is protected")))
                } else {
                    host.appx.remove_provisioned(id).map(|found| {
                        if found {
                            "removed".into()
                        } else {
                            "no provisioned copy".into()
                        }
                    })
                }
            }
            // `apply` checks the input again here, with admin rights.
            Action::HealthFix { fix } => fix.apply(host.health.as_mut()).and_then(|undo| {
                serde_json::to_string(&undo).map_err(|e| Error::msg(e.to_string()))
            }),
            Action::HealthUndo { undo } => undo.apply(host.health.as_mut()).map(|_| String::new()),
        };
        // Save after every action, so undo information is never lost.
        journal.save(&job.journal)?;
        out.results.push(ActionResult {
            action: action.describe(),
            ok: result.is_ok(),
            message: match result {
                Ok(m) => m,
                Err(e) => e.to_string(),
            },
        });
    }
    Ok(out)
}

/// Entry point of `ngplus.exe run-elevated <job.toml>`.
pub fn execute_job_file(path: &Path) -> Result<()> {
    let job: ElevatedJob = crate::error::read_toml(path)?;
    let result = perform(&mut Host::real(), &job)?;
    crate::error::write_toml(&job.result, &result)
}

/// Starts `ngplus.exe run-elevated` with UAC, waits for it, and returns
/// what it did. Fails if the user says no to the UAC prompt.
pub fn run_elevated(actions: Vec<Action>, journal: &Path) -> Result<ElevatedResult> {
    let dir = crate::paths::local_data_dir()
        .map_err(|e| Error::msg(e.to_string()))?
        .join("jobs");
    crate::error::create_dir_all(&dir)?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let job_path = dir.join(format!("elevated-{stamp}.toml"));
    let result_path = dir.join(format!("elevated-{stamp}-result.toml"));
    let job = ElevatedJob {
        journal: journal.to_path_buf(),
        result: result_path.clone(),
        actions,
        user_sid: current_user_sid(),
    };
    crate::error::write_toml(&job_path, &job)?;

    let exe = std::env::current_exe().map_err(|e| Error::msg(e.to_string()))?;
    let script = format!(
        "$p = Start-Process -FilePath {} -ArgumentList @('run-elevated', {}) -Verb RunAs -Wait -PassThru -WindowStyle Hidden; exit $p.ExitCode",
        crate::process::ps_quote(&exe.to_string_lossy()),
        crate::process::ps_quote(&format!("\"{}\"", job_path.display())),
    );
    let out = crate::process::powershell(&script)?;
    if !result_path.is_file() {
        let why = crate::process::first_line(&out.stderr).unwrap_or("");
        return Err(if why.contains("canceled") || why.contains("cancelled") {
            Error::msg("Windows didn't get admin permission (the prompt was declined).")
        } else {
            Error::msg(format!("the admin step didn't finish. {why}"))
        });
    }
    let result: ElevatedResult = crate::error::read_toml(&result_path)?;
    // The job files are ours; they're only kept until the result is read.
    let _ = std::fs::remove_file(&job_path);
    let _ = std::fs::remove_file(&result_path);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::{Hive, RegData, Registry};

    #[test]
    fn job_file_roundtrip() {
        let job = ElevatedJob {
            journal: PathBuf::from(r"C:\j.toml"),
            result: PathBuf::from(r"C:\r.toml"),
            user_sid: None,
            actions: vec![
                Action::ApplyTweak { id: "a".into() },
                Action::UndoTweak { id: "b".into() },
            ],
        };
        let text = toml::to_string(&job).unwrap();
        assert!(text.contains("kind = \"apply_tweak\""));
        assert_eq!(toml::from_str::<ElevatedJob>(&text).unwrap(), job);
    }

    #[test]
    fn perform_applies_undoes_and_reports() {
        let dir = tempfile::tempdir().unwrap();
        let job = ElevatedJob {
            journal: dir.path().join("j.toml"),
            result: dir.path().join("r.toml"),
            user_sid: None,
            actions: vec![
                Action::ApplyTweak {
                    id: "taskbar_left".into(),
                },
                Action::ApplyTweak { id: "nope".into() },
                Action::UndoTweak {
                    id: "taskbar_left".into(),
                },
                Action::UndoTweak {
                    id: "taskbar_left".into(),
                },
            ],
        };
        let mut host = Host::fake();
        let result = perform(&mut host, &job).unwrap();
        let ok: Vec<bool> = result.results.iter().map(|r| r.ok).collect();
        assert_eq!(ok, [true, false, true, false]);
        assert_eq!(
            host.fake_reg()
                .get(
                    Hive::CurrentUser,
                    r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
                    "TaskbarAl"
                )
                .unwrap(),
            None::<RegData>
        );
        assert!(Journal::load(&job.journal).unwrap().applied.is_empty());
    }

    #[test]
    fn whoami_sid_is_parsed() {
        assert_eq!(
            parse_whoami_sid("\"desktop-1\\\\tester\",\"S-1-5-21-1-2-3-1001\"\r\n").as_deref(),
            Some("S-1-5-21-1-2-3-1001")
        );
        assert_eq!(parse_whoami_sid(""), None);
        assert_eq!(parse_whoami_sid("ERROR: something"), None);
    }

    #[test]
    fn another_admin_account_gets_no_settings_for_the_user() {
        let dir = tempfile::tempdir().unwrap();
        let job = ElevatedJob {
            journal: dir.path().join("j.toml"),
            result: dir.path().join("r.toml"),
            user_sid: Some("S-1-5-21-1-2-3-1001".into()),
            actions: vec![
                // HKCU policy: the user's own account.
                Action::ApplyTweak {
                    id: "tailored_experiences_off".into(),
                },
                // HKLM: the same for every account.
                Action::ApplyTweak {
                    id: "telemetry_required".into(),
                },
            ],
        };
        let mut host = Host::fake();
        let result = perform_as(&mut host, &job, true).unwrap();
        let ok: Vec<bool> = result.results.iter().map(|r| r.ok).collect();
        assert_eq!(ok, [false, true], "{result:?}");
        assert!(result.results[0].message.contains("different account"));
        assert_eq!(
            host.fake_reg()
                .get(
                    Hive::CurrentUser,
                    r"Software\Policies\Microsoft\Windows\CloudContent",
                    "DisableTailoredExperiencesWithDiagnosticData"
                )
                .unwrap(),
            None::<RegData>
        );

        // The same account: applied, and undone the same way.
        let result = perform_as(&mut host, &job, false).unwrap();
        assert!(result.results[0].ok, "{result:?}");
        let undo = ElevatedJob {
            actions: vec![Action::UndoTweak {
                id: "tailored_experiences_off".into(),
            }],
            ..job.clone()
        };
        let result = perform_as(&mut host, &undo, true).unwrap();
        assert!(!result.results[0].ok, "{result:?}");
        let result = perform_as(&mut host, &undo, false).unwrap();
        assert!(result.results[0].ok, "{result:?}");
    }

    #[test]
    fn health_actions_check_input_and_return_undo() {
        use crate::health::{FakeHealthSys, Fix, Undo};
        use crate::host::StartMode;
        let dir = tempfile::tempdir().unwrap();
        let mut sys = FakeHealthSys::default();
        sys.services
            .insert("examplesvc".into(), StartMode::Automatic);
        sys.services.insert("wuauserv".into(), StartMode::Manual);
        let mut host = Host::fake();
        host.health = Box::new(sys);
        let job = ElevatedJob {
            journal: dir.path().join("j.toml"),
            result: dir.path().join("r.toml"),
            user_sid: None,
            actions: vec![
                Action::HealthFix {
                    fix: Fix::ServiceManual {
                        name: "ExampleSvc".into(),
                    },
                },
                Action::HealthFix {
                    fix: Fix::ServiceManual {
                        name: "wuauserv".into(),
                    },
                },
                Action::HealthUndo {
                    undo: Undo::RunValue {
                        location: "HKLM Run".into(),
                        name: "Example".into(),
                        value: crate::health::RawValue {
                            kind: 1,
                            data: "41".into(),
                        },
                    },
                },
            ],
        };
        // The job file survives TOML.
        let text = toml::to_string(&job).unwrap();
        assert_eq!(toml::from_str::<ElevatedJob>(&text).unwrap(), job);

        let result = perform(&mut host, &job).unwrap();
        let ok: Vec<bool> = result.results.iter().map(|r| r.ok).collect();
        assert_eq!(ok, [true, false, true], "{result:?}");
        let undo: Undo = serde_json::from_str(&result.results[0].message).unwrap();
        assert_eq!(
            undo,
            Undo::Service {
                name: "ExampleSvc".into(),
                start: StartMode::Automatic
            }
        );
    }
}
