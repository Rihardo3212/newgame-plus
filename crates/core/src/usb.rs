//! "Prepare USB": adds an answer file (`Autounattend.xml`) and a copy of
//! NewGame+ to a Windows install USB stick, so setup skips the Microsoft
//! account and privacy screens and NewGame+ opens at the first sign-in.
//!
//! Setup still asks for the disk to install to and for a local account:
//! nothing is wiped automatically and no password is stored. The answer file
//! lives in `data/autounattend.xml`.
//!
//! Nothing on the stick is deleted: an answer file that is already there and
//! not ours is renamed first, and "remove" only removes NewGame+'s own files
//! and puts the renamed one back.

use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::job::{ItemKind, Preview, PreviewItem, Step, StepContext, StepReport};
use crate::system::{Drive, DriveKind};

/// The answer file written to the stick.
pub const ANSWER_FILE: &str = include_str!("../../../data/autounattend.xml");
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

fn io<'a>(action: &'static str, path: &'a Path) -> impl FnOnce(std::io::Error) -> Error + 'a {
    move |e| Error::io(action, path, e)
}

/// Adds the answer file and NewGame+ to a setup stick.
pub struct PrepareUsbStep {
    root: PathBuf,
    exe: PathBuf,
}

impl PrepareUsbStep {
    /// `root` is the stick ("E:\"), `exe` the ngplus.exe to copy.
    pub fn new(root: impl Into<PathBuf>, exe: impl Into<PathBuf>) -> Self {
        PrepareUsbStep {
            root: root.into(),
            exe: exe.into(),
        }
    }

    fn check(&self) -> Result<UsbState> {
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
            format!("{SETUP_DIR}\\ngplus.exe"),
            "copied to the desktop during setup; opens After reset at the first sign-in",
        ));
        items.push(PreviewItem::new(
            ItemKind::Info,
            "Still up to you in setup",
            "language, edition, the disk to install to, and your local account and password",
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
        std::fs::write(&answer, ANSWER_FILE).map_err(io("write", &answer))?;
        ctx.log(format!("wrote {}", answer.display()));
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
        assert!(ANSWER_FILE.contains(MARKER));
        let doc = roxmltree::Document::parse(ANSWER_FILE).expect("well-formed XML");
        let names: Vec<&str> = doc
            .descendants()
            .filter(|n| n.is_element())
            .map(|n| n.tag_name().name())
            .collect();
        for needed in [
            "HideOnlineAccountScreens",
            "HideEULAPage",
            "ProtectYourPC",
            "FirstLogonCommands",
            "RunSynchronous",
        ] {
            assert!(names.contains(&needed), "{needed}");
        }
        // Never wipe a disk, make an account or store a password.
        for never in [
            "DiskConfiguration",
            "InstallTo",
            "UserAccounts",
            "LocalAccounts",
            "AutoLogon",
            "Password",
            "ProductKey",
        ] {
            assert!(!names.contains(&never), "{never}");
        }
        // The copy command and the answer file agree on the folder name.
        assert!(ANSWER_FILE.contains(&format!("{SETUP_DIR}\\ngplus.exe")));
        assert!(ANSWER_FILE.contains("--open after-reset"));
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
        let mut prep = PrepareUsbStep::new(&root, &exe);
        run(&mut prep);
        let state = UsbState::read(&root);
        assert!(state.prepared);
        assert_eq!(
            std::fs::read_to_string(root.join(SETUP_DIR).join("ngplus.exe")).unwrap(),
            "exe"
        );
        // Preparing again just updates it.
        run(&mut PrepareUsbStep::new(&root, &exe));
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
        let mut prep = PrepareUsbStep::new(&root, &exe);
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
        assert!(PrepareUsbStep::new(&root, &exe).preview().is_err());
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
        assert!(PrepareUsbStep::new(dir.path(), &exe).preview().is_err());
    }
}
