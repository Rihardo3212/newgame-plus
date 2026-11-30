//! "Prepare USB": adds an answer file (`Autounattend.xml`) and a copy of
//! NewGame+ to a Windows install USB stick, so setup skips the Microsoft
//! account and privacy screens and NewGame+ opens at the first sign-in.
//!
//! Setup still asks for the disk to install to, so nothing is wiped
//! automatically. The local account is made by the answer file with the name
//! the user picks and no password (newer setup builds stop when the account
//! screens are hidden and no account is given). The answer file template
//! lives in `data/autounattend.xml`.
//!
//! Nothing on the stick is deleted: an answer file that is already there and
//! not ours is renamed first, and "remove" only removes NewGame+'s own files
//! and puts the renamed one back.

use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::job::{ItemKind, Preview, PreviewItem, Step, StepContext, StepReport};
use crate::system::{Drive, DriveKind};

/// The answer file template; [`answer_file`] fills in the account name.
pub const ANSWER_TEMPLATE: &str = include_str!("../../../data/autounattend.xml");
/// Replaced by the account name in the template.
const ACCOUNT_SLOT: &str = "{{ACCOUNT}}";
/// Longest local account name Windows allows.
const MAX_ACCOUNT_LEN: usize = 20;
/// Names Windows keeps for itself (built-in accounts and groups).
const RESERVED_NAMES: &[&str] = &[
    "administrator",
    "administrators",
    "guest",
    "guests",
    "user",
    "users",
    "defaultaccount",
    "defaultuser0",
    "wdagutilityaccount",
    "system",
    "everyone",
];
/// Found in every answer file NewGame+ writes.
pub const MARKER: &str = "Made by NewGame+";
/// Setup only looks for this name, at the root of the drive.
pub const ANSWER_NAME: &str = "Autounattend.xml";
/// An answer file that was already on the stick is renamed to this.
pub const KEPT_NAME: &str = "Autounattend (before NewGame+).xml";
/// Folder on the stick with the copy of NewGame+ (the answer file looks for it).
pub const SETUP_DIR: &str = "NewGamePlus-setup";

const README: &str = "This folder was added by NewGame+ (Prepare USB).\r\n\
\r\n\
Windows setup copies ngplus.exe from here to the desktop and opens it at the\r\n\
first sign-in. Autounattend.xml at the root of the stick makes setup skip the\r\n\
Microsoft account and privacy screens.\r\n\
\r\n\
To install Windows the normal way, use \"Remove from USB\" in NewGame+, or\r\n\
delete Autounattend.xml and this folder.\r\n";

/// A drive that holds Windows setup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallUsb {
    /// "E:"
    pub letter: String,
    pub label: String,
    pub size: u64,
    pub state: UsbState,
}

impl InstallUsb {
    pub fn root(&self) -> PathBuf {
        PathBuf::from(format!("{}\\", self.letter))
    }

    /// "E: ESD-USB · 32.0 GB"
    pub fn describe(&self) -> String {
        let label = if self.label.is_empty() {
            String::new()
        } else {
            format!(" {}", self.label)
        };
        format!(
            "{}{label} · {}",
            self.letter,
            crate::paths::format_bytes(self.size)
        )
    }
}

/// What NewGame+ finds on a setup stick.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsbState {
    /// `Autounattend.xml` is NewGame+'s.
    pub prepared: bool,
    /// An `Autounattend.xml` from someone else is at the root.
    pub other_answer_file: bool,
    /// An earlier answer file NewGame+ renamed is there.
    pub kept_answer_file: bool,
}

impl UsbState {
    pub fn read(root: &Path) -> UsbState {
        let answer = root.join(ANSWER_NAME);
        let ours = std::fs::read_to_string(&answer)
            .map(|t| t.contains(MARKER))
            .ok();
        UsbState {
            prepared: ours == Some(true) && root.join(SETUP_DIR).join("ngplus.exe").is_file(),
            other_answer_file: answer.is_file() && ours != Some(true),
            kept_answer_file: root.join(KEPT_NAME).is_file(),
        }
    }
}

/// Windows setup media: `setup.exe` and `sources\install.wim/esd/swm`.
pub fn is_windows_setup(root: &Path) -> bool {
    root.join("setup.exe").is_file()
        && ["install.wim", "install.esd", "install.swm"]
            .iter()
            .any(|f| root.join("sources").join(f).is_file())
}

/// Setup sticks among `drives` (never the Windows drive or network drives).
pub fn find_install_usbs(drives: &[Drive]) -> Vec<InstallUsb> {
    drives
        .iter()
        .filter(|d| !d.is_windows && matches!(d.kind, DriveKind::Removable | DriveKind::Local))
        .filter_map(|d| {
            let root = PathBuf::from(format!("{}\\", d.letter));
            is_windows_setup(&root).then(|| InstallUsb {
                letter: d.letter.clone(),
                label: d.label.clone(),
                size: d.size,
                state: UsbState::read(&root),
            })
        })
        .collect()
}

/// Checks a local account name the way Windows does and returns it trimmed,
/// or says what is wrong with it.
pub fn check_account_name(name: &str) -> std::result::Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Type a name for the Windows account.".into());
    }
    if name.chars().count() > MAX_ACCOUNT_LEN {
        return Err(format!(
            "The account name can be at most {MAX_ACCOUNT_LEN} characters."
        ));
    }
    const NOT_ALLOWED: &str = "\"/\\[]:;|=,+*?<>@%";
    if let Some(c) = name
        .chars()
        .find(|c| NOT_ALLOWED.contains(*c) || c.is_control())
    {
        return Err(format!("The account name can't contain {c}"));
    }
    if name.chars().all(|c| c == '.' || c == ' ') {
        return Err("The account name needs a letter or number.".into());
    }
    if RESERVED_NAMES.contains(&name.to_lowercase().as_str()) {
        return Err(format!(
            "\"{name}\" is reserved by Windows; pick another name."
        ));
    }
    Ok(name.to_string())
}

/// The current Windows user name, when it would also work as the new
/// account's name (a suggestion for the name field).
pub fn suggested_account_name() -> Option<String> {
    std::env::var("USERNAME")
        .ok()
        .and_then(|n| check_account_name(&n).ok())
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// The answer file for a local account called `account` (already checked
/// with [`check_account_name`]).
pub fn answer_file(account: &str) -> String {
    ANSWER_TEMPLATE.replace(ACCOUNT_SLOT, &xml_escape(account))
}

fn io<'a>(action: &'static str, path: &'a Path) -> impl FnOnce(std::io::Error) -> Error + 'a {
    move |e| Error::io(action, path, e)
}

/// Adds the answer file and NewGame+ to a setup stick.
pub struct PrepareUsbStep {
    root: PathBuf,
    exe: PathBuf,
    account: String,
}

impl PrepareUsbStep {
    /// `root` is the stick ("E:\"), `exe` the ngplus.exe to copy, `account`
    /// the name of the local account setup makes.
    pub fn new(root: impl Into<PathBuf>, exe: impl Into<PathBuf>, account: &str) -> Self {
        PrepareUsbStep {
            root: root.into(),
            exe: exe.into(),
            account: account.trim().to_string(),
        }
    }

    fn check(&self) -> Result<UsbState> {
        check_account_name(&self.account).map_err(Error::Message)?;
        if !is_windows_setup(&self.root) {
            return Err(Error::Message(format!(
                "{} is not a Windows setup USB (no setup.exe and sources\\install.wim). \
                 Make one with Microsoft's Media Creation Tool first.",
                self.root.display()
            )));
        }
        if !self.exe.is_file() {
            return Err(Error::Message(format!(
                "{} was not found",
                self.exe.display()
            )));
        }
        let state = UsbState::read(&self.root);
        if state.other_answer_file && state.kept_answer_file {
            return Err(Error::Message(format!(
                "{} already has {ANSWER_NAME} and {KEPT_NAME}. Move one of them off the stick first.",
                self.root.display()
            )));
        }
        Ok(state)
    }
}

impl Step for PrepareUsbStep {
    fn title(&self) -> String {
        "Prepare USB".into()
    }

    fn preview(&mut self) -> Result<Preview> {
        let state = self.check()?;
        let mut items = Vec::new();
        if state.other_answer_file {
            items.push(PreviewItem::new(
                ItemKind::Change,
                format!("{ANSWER_NAME} that is already there"),
                format!("renamed to \"{KEPT_NAME}\"; Remove from USB puts it back"),
            ));
        }
        items.push(PreviewItem::new(
            ItemKind::Add,
            ANSWER_NAME,
            if state.prepared {
                "updated; skips the Microsoft account, license and privacy screens"
            } else {
                "skips the Microsoft account, license and privacy screens"
            },
        ));
        items.push(PreviewItem::new(
            ItemKind::Add,
            format!("Local account \"{}\"", self.account),
            "made by setup with no password and signed in to once by itself; add a \
             password afterwards in Settings → Accounts → Sign-in options",
        ));
        items.push(PreviewItem::new(
            ItemKind::Add,
            format!("{SETUP_DIR}\\ngplus.exe"),
            "copied to the desktop during setup; opens After reset at the first sign-in",
        ));
        items.push(PreviewItem::new(
            ItemKind::Info,
            "Still up to you in setup",
            "language, edition, the disk to install to, then region and keyboard",
        ));
        items.push(PreviewItem::new(
            ItemKind::Warning,
            "Keep the stick in",
            "until the desktop shows, so NewGame+ can be copied over",
        ));
        Ok(Preview {
            summary: format!("Prepare the setup USB on {}", self.root.display()),
            items,
        })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        let state = self.check()?;
        let answer = self.root.join(ANSWER_NAME);
        if state.other_answer_file {
            let kept = self.root.join(KEPT_NAME);
            std::fs::rename(&answer, &kept).map_err(io("rename", &answer))?;
            ctx.log(format!(
                "renamed {} to {}",
                answer.display(),
                kept.display()
            ));
        }
        let dir = self.root.join(SETUP_DIR);
        std::fs::create_dir_all(&dir).map_err(io("create", &dir))?;
        ctx.progress(0.2, "Copying NewGame+…");
        let target = dir.join("ngplus.exe");
        std::fs::copy(&self.exe, &target).map_err(io("copy to", &target))?;
        ctx.log(format!("copied NewGame+ to {}", target.display()));
        let readme = dir.join("README.txt");
        std::fs::write(&readme, README).map_err(io("write", &readme))?;
        ctx.progress(0.9, "Writing the answer file…");
        std::fs::write(&answer, answer_file(&self.account)).map_err(io("write", &answer))?;
        ctx.log(format!(
            "wrote {} (local account \"{}\")",
            answer.display(),
            self.account
        ));
        ctx.progress(1.0, "Done");
        let mut report = StepReport::new(format!(
            "{} is ready: boot from it to reinstall Windows",
            self.root.display()
        ));
        if state.other_answer_file {
            report.warnings.push(format!(
                "The earlier answer file is kept as \"{KEPT_NAME}\"."
            ));
        }
        Ok(report)
    }
}

/// Takes NewGame+'s files off a setup stick and puts back an answer file it
/// renamed.
pub struct UnprepareUsbStep {
    root: PathBuf,
}

impl UnprepareUsbStep {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        UnprepareUsbStep { root: root.into() }
    }

    fn ours(&self) -> Vec<PathBuf> {
        let dir = self.root.join(SETUP_DIR);
        let mut out = Vec::new();
        let answer = self.root.join(ANSWER_NAME);
        if std::fs::read_to_string(&answer).is_ok_and(|t| t.contains(MARKER)) {
            out.push(answer);
        }
        for f in ["ngplus.exe", "README.txt"] {
            let p = dir.join(f);
            if p.is_file() {
                out.push(p);
            }
        }
        out
    }
}

impl Step for UnprepareUsbStep {
    fn title(&self) -> String {
        "Remove from USB".into()
    }

    fn preview(&mut self) -> Result<Preview> {
        let mut items: Vec<PreviewItem> = self
            .ours()
            .iter()
            .map(|p| {
                PreviewItem::new(
                    ItemKind::Remove,
                    p.strip_prefix(&self.root)
                        .unwrap_or(p)
                        .display()
                        .to_string(),
                    "added by NewGame+",
                )
            })
            .collect();
        let state = UsbState::read(&self.root);
        if state.kept_answer_file && !state.other_answer_file {
            items.push(PreviewItem::new(
                ItemKind::Change,
                KEPT_NAME,
                format!("renamed back to {ANSWER_NAME}"),
            ));
        }
        let summary = if items.is_empty() {
            "Nothing from NewGame+ on this stick".to_string()
        } else {
            format!("Make {} a normal setup USB again", self.root.display())
        };
        Ok(Preview { summary, items })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        let files = self.ours();
        for f in &files {
            std::fs::remove_file(f).map_err(io("remove", f))?;
            ctx.log(format!("removed {}", f.display()));
        }
        // Only goes if empty, so the user's own files in it stay.
        let _ = std::fs::remove_dir(self.root.join(SETUP_DIR));
        let state = UsbState::read(&self.root);
        let mut restored = false;
        if state.kept_answer_file && !state.other_answer_file {
            let kept = self.root.join(KEPT_NAME);
            let answer = self.root.join(ANSWER_NAME);
            std::fs::rename(&kept, &answer).map_err(io("rename", &kept))?;
            ctx.log(format!("put back {}", answer.display()));
            restored = true;
        }
        ctx.progress(1.0, "Done");
        Ok(StepReport::new(format!(
            "Removed {} file{}{}",
            files.len(),
            if files.len() == 1 { "" } else { "s" },
            if restored {
                " and put the earlier answer file back"
            } else {
                ""
            }
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::job::StepContext;

    fn stick() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("usb");
        std::fs::create_dir_all(root.join("sources")).unwrap();
        std::fs::write(root.join("setup.exe"), "setup").unwrap();
        std::fs::write(root.join("sources").join("install.esd"), "image").unwrap();
        let exe = dir.path().join("ngplus.exe");
        std::fs::write(&exe, "exe").unwrap();
        (dir, root, exe)
    }

    fn ctx_run(step: &mut dyn Step) -> Result<StepReport> {
        let (tx, _rx) = std::sync::mpsc::channel();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let log = crate::job::JobLog::none();
        step.run(&StepContext::new(0, &tx, &cancel, &log))
    }

    fn run(step: &mut dyn Step) -> StepReport {
        step.preview().unwrap();
        ctx_run(step).unwrap()
    }

    #[test]
    fn answer_file_is_valid_and_safe() {
        assert!(ANSWER_TEMPLATE.contains(MARKER));
        let text = answer_file("Gamer & Co");
        assert!(!text.contains(ACCOUNT_SLOT));
        let doc = roxmltree::Document::parse(&text).expect("well-formed XML");
        let account: Vec<&str> = doc
            .descendants()
            .filter(|n| {
                n.has_tag_name("Name")
                    || n.has_tag_name("DisplayName")
                    || n.has_tag_name("Username")
            })
            .filter_map(|n| n.text())
            .collect();
        assert_eq!(account, ["Gamer & Co", "Gamer & Co", "Gamer & Co"]);
        // Passwords are there only to say "none".
        let passwords: Vec<&str> = doc
            .descendants()
            .filter(|n| n.has_tag_name("Password"))
            .map(|p| {
                p.children()
                    .find(|n| n.has_tag_name("Value"))
                    .and_then(|v| v.text())
                    .unwrap_or("")
            })
            .collect();
        assert_eq!(passwords, ["", ""]);
        // It signs in by itself only once.
        let count = doc
            .descendants()
            .find(|n| n.has_tag_name("LogonCount"))
            .and_then(|n| n.text());
        assert_eq!(count, Some("1"));
        let names: Vec<&str> = doc
            .descendants()
            .filter(|n| n.is_element())
            .map(|n| n.tag_name().name())
            .collect();
        // Setup ignores an answer file on the stick that has no windowsPE
        // pass, so specialize and oobeSystem would never run.
        let passes: Vec<&str> = doc
            .descendants()
            .filter(|n| n.has_tag_name("settings"))
            .filter_map(|n| n.attribute("pass"))
            .collect();
        assert_eq!(passes, ["windowsPE", "specialize", "oobeSystem"]);
        for needed in [
            "AcceptEula",
            "HideOnlineAccountScreens",
            "HideLocalAccountScreen",
            "LocalAccount",
            "AutoLogon",
            "HideEULAPage",
            "ProtectYourPC",
            "FirstLogonCommands",
            "RunSynchronous",
        ] {
            assert!(names.contains(&needed), "{needed}");
        }
        // Never wipe a disk or carry a key.
        for never in ["DiskConfiguration", "InstallTo", "ProductKey"] {
            assert!(!names.contains(&never), "{never}");
        }
        // The copy command and the answer file agree on the folder name.
        assert!(text.contains(&format!("{SETUP_DIR}\\ngplus.exe")));
        assert!(text.contains("--open after-reset"));
        // Explorer waits for RunOnce entries before the desktop counts as
        // ready; NewGame+ stays open, so it must be started, not run.
        assert!(text.contains(r#"/d "cmd.exe /c start \"\" "#));
    }

    #[test]
    fn account_names_follow_windows_rules() {
        assert_eq!(check_account_name("  Alex ").unwrap(), "Alex");
        assert_eq!(check_account_name("Gamer & Co").unwrap(), "Gamer & Co");
        assert!(check_account_name("ÄŗņēŠ").is_ok());
        for bad in [
            "",
            "   ",
            "...",
            "a/b",
            "a\\b",
            "x@y",
            "a\"b",
            "abcdefghijklmnopqrstu",
            "Administrator",
            "user",
            "Guest",
        ] {
            assert!(check_account_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn finds_only_setup_media() {
        let (_d, root, _exe) = stick();
        assert!(is_windows_setup(&root));
        assert!(!is_windows_setup(root.join("sources").as_path()));
    }

    #[test]
    fn prepare_then_remove_leaves_the_stick_as_it_was() {
        let (_d, root, exe) = stick();
        // A name Windows would refuse stops it before anything is written.
        assert!(PrepareUsbStep::new(&root, &exe, "Guest").preview().is_err());
        assert!(!root.join(ANSWER_NAME).exists());
        let mut prep = PrepareUsbStep::new(&root, &exe, "Alex");
        run(&mut prep);
        let state = UsbState::read(&root);
        assert!(state.prepared);
        let written = std::fs::read_to_string(root.join(ANSWER_NAME)).unwrap();
        assert!(written.contains("<Name>Alex</Name>"));
        assert_eq!(
            std::fs::read_to_string(root.join(SETUP_DIR).join("ngplus.exe")).unwrap(),
            "exe"
        );
        // Preparing again just updates it.
        run(&mut PrepareUsbStep::new(&root, &exe, "Alex"));
        assert!(!root.join(KEPT_NAME).exists());

        run(&mut UnprepareUsbStep::new(&root));
        assert!(!root.join(ANSWER_NAME).exists());
        assert!(!root.join(SETUP_DIR).exists());
        assert!(root.join("setup.exe").is_file());
    }

    #[test]
    fn an_existing_answer_file_is_kept_and_put_back() {
        let (_d, root, exe) = stick();
        std::fs::write(root.join(ANSWER_NAME), "<unattend>mine</unattend>").unwrap();
        let mut prep = PrepareUsbStep::new(&root, &exe, "Alex");
        let preview = prep.preview().unwrap();
        assert!(preview.items.iter().any(|i| i.kind == ItemKind::Change));
        ctx_run(&mut prep).unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join(KEPT_NAME)).unwrap(),
            "<unattend>mine</unattend>"
        );
        assert!(UsbState::read(&root).prepared);

        // A file the user added to our folder stays, and so does the folder.
        std::fs::write(root.join(SETUP_DIR).join("notes.txt"), "mine").unwrap();
        run(&mut UnprepareUsbStep::new(&root));
        assert_eq!(
            std::fs::read_to_string(root.join(ANSWER_NAME)).unwrap(),
            "<unattend>mine</unattend>"
        );
        assert!(!root.join(KEPT_NAME).exists());
        assert!(root.join(SETUP_DIR).join("notes.txt").is_file());
    }

    #[test]
    fn refuses_when_it_would_have_to_overwrite() {
        let (_d, root, exe) = stick();
        std::fs::write(root.join(ANSWER_NAME), "a").unwrap();
        std::fs::write(root.join(KEPT_NAME), "b").unwrap();
        assert!(PrepareUsbStep::new(&root, &exe, "Alex").preview().is_err());
        assert_eq!(
            std::fs::read_to_string(root.join(ANSWER_NAME)).unwrap(),
            "a"
        );
    }

    #[test]
    fn refuses_a_stick_without_setup() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("ngplus.exe");
        std::fs::write(&exe, "exe").unwrap();
        assert!(
            PrepareUsbStep::new(dir.path(), &exe, "Alex")
                .preview()
                .is_err()
        );
    }
}
