//! Running admin-only actions. NewGame+ runs as the normal user; the first
//! time a job needs admin rights it starts itself once more, elevated
//! (`ngplus.exe elevated-session <pipe> <pid>`), and Windows shows its usual
//! UAC prompt. That helper stays for the rest of the job and does the admin
//! parts of every step, so one job asks once. It talks to the app over a
//! private named pipe (see [`crate::elevate_pipe`]) and exits when the job
//! ends.

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::Mutex;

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

/// One request to the elevated helper.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ElevatedJob {
    /// Undo journal of the user who started the job.
    pub journal: PathBuf,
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

/// The helper's loop: one JSON request per line in, one JSON result per
/// line out, until the app closes the pipe.
pub fn serve(
    mut reader: impl BufRead,
    mut writer: impl Write,
    host: &mut Host,
    other_account: impl Fn(&ElevatedJob) -> bool,
) -> Result<()> {
    let io = |e: std::io::Error| Error::msg(format!("admin helper pipe: {e}"));
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).map_err(io)? == 0 {
            return Ok(());
        }
        let result = match serde_json::from_str::<ElevatedJob>(line.trim()) {
            Ok(job) => {
                perform_as(host, &job, other_account(&job)).unwrap_or_else(|e| ElevatedResult {
                    results: vec![ActionResult {
                        action: "admin job".into(),
                        ok: false,
                        message: e.to_string(),
                    }],
                })
            }
            Err(e) => ElevatedResult {
                results: vec![ActionResult {
                    action: "admin job".into(),
                    ok: false,
                    message: format!("unreadable request: {e}"),
                }],
            },
        };
        let text = serde_json::to_string(&result).map_err(|e| Error::msg(e.to_string()))?;
        writeln!(writer, "{text}").map_err(io)?;
        writer.flush().map_err(io)?;
    }
}

/// Entry point of `ngplus.exe elevated-session <pipe> <pid>`.
pub fn run_session(pipe: &str, parent_pid: u32) -> Result<()> {
    let (reader, writer) = crate::elevate_pipe::connect(pipe, parent_pid)?;
    let me = current_user_sid();
    serve(reader, writer, &mut Host::real(), |job| {
        match (&job.user_sid, &me) {
            (Some(theirs), Some(me)) => !theirs.eq_ignore_ascii_case(me),
            _ => false,
        }
    })
}

/// The app's side of one request: sends it and reads the answer.
fn exchange(
    reader: &mut impl BufRead,
    writer: &mut impl Write,
    job: &ElevatedJob,
) -> Result<ElevatedResult> {
    let stopped = |e: std::io::Error| Error::msg(format!("the admin helper stopped ({e})"));
    let text = serde_json::to_string(job).map_err(|e| Error::msg(e.to_string()))?;
    writeln!(writer, "{text}").map_err(stopped)?;
    writer.flush().map_err(stopped)?;
    let mut line = String::new();
    if reader.read_line(&mut line).map_err(stopped)? == 0 {
        return Err(Error::msg("the admin helper stopped"));
    }
    serde_json::from_str(line.trim()).map_err(|e| Error::parse("admin helper answer", e))
}

#[derive(Default)]
struct Session {
    helper: Option<crate::elevate_pipe::Helper>,
    /// The prompt was declined during this job: don't ask again.
    declined: bool,
}

static SESSION: Mutex<Session> = Mutex::new(Session {
    helper: None,
    declined: false,
});

/// Ends the job's admin helper (it exits when the pipe closes). The next
/// job asks again. Called when a job finishes.
pub fn end_session() {
    let mut s = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    s.helper = None;
    s.declined = false;
}

/// Does the actions with admin rights and returns what happened. The first
/// call in a job asks Windows for permission (UAC); later calls in the same
/// job reuse the helper. Fails if the prompt is declined.
pub fn run_elevated(actions: Vec<Action>, journal: &std::path::Path) -> Result<ElevatedResult> {
    let job = ElevatedJob {
        journal: journal.to_path_buf(),
        actions,
        user_sid: current_user_sid(),
    };
    let mut s = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    if s.declined {
        return Err(Error::msg(crate::elevate_pipe::DECLINED));
    }
    if s.helper.is_none() {
        let exe = std::env::current_exe().map_err(|e| Error::msg(e.to_string()))?;
        match crate::elevate_pipe::start(&exe) {
            Ok(h) => s.helper = Some(h),
            Err(crate::elevate_pipe::StartError::Declined) => {
                s.declined = true;
                return Err(Error::msg(crate::elevate_pipe::DECLINED));
            }
            Err(crate::elevate_pipe::StartError::Other(e)) => return Err(e),
        }
    }
    let Some(helper) = s.helper.as_mut() else {
        return Err(Error::msg("the admin helper isn't running"));
    };
    let result = exchange(&mut helper.reader, &mut helper.writer, &job);
    if result.is_err() {
        // It's gone; the next call starts a new one.
        s.helper = None;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::{Hive, RegData, Registry};

    #[test]
    fn job_file_roundtrip() {
        let job = ElevatedJob {
            journal: PathBuf::from(r"C:\j.toml"),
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
    fn helper_answers_each_request_over_a_pipe() {
        let dir = tempfile::tempdir().unwrap();
        let (req_r, mut req_w) = std::io::pipe().unwrap();
        let (mut ans_r, ans_w) = std::io::pipe().unwrap();
        let helper = std::thread::spawn(move || {
            let mut host = Host::fake();
            serve(std::io::BufReader::new(req_r), ans_w, &mut host, |_| false).unwrap();
        });
        let mut reader = std::io::BufReader::new(&mut ans_r);
        let job = |id: &str| ElevatedJob {
            journal: dir.path().join("j.toml"),
            user_sid: None,
            actions: vec![Action::ApplyTweak { id: id.into() }],
        };
        // Two requests on one helper: one prompt per job.
        let first = exchange(&mut reader, &mut req_w, &job("taskbar_left")).unwrap();
        assert!(first.results[0].ok, "{first:?}");
        let second = exchange(&mut reader, &mut req_w, &job("nope")).unwrap();
        assert!(!second.results[0].ok);
        // A broken request gets an answer, not a dead helper.
        writeln!(req_w, "not json").unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert!(line.contains("unreadable request"), "{line}");
        // Closing the pipe ends the helper.
        drop(req_w);
        helper.join().unwrap();
        assert_eq!(
            Journal::load(&dir.path().join("j.toml"))
                .unwrap()
                .applied
                .len(),
            1
        );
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
        // A request survives serialising.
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
