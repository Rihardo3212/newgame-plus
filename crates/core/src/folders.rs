//! Folders: copy chosen folders into the backup and back again.
//!
//! Paths are stored with `%USERPROFILE%`-style variables, so they land in the
//! right place even if the user name changes. Restoring never overwrites a
//! file silently: files that differ are left alone, or (when the user picks
//! it) the existing file is kept under a new name first.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use serde::{Deserialize, Serialize};

use crate::backup_dir::{BackupDir, plural};
use crate::error::{Error, Result};
use crate::job::{ItemKind, Preview, PreviewItem, Step, StepContext, StepReport};
use crate::paths::format_bytes;
use crate::profile::FolderSpec;

/// One file to copy, relative to its folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub rel: PathBuf,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

/// The files of one folder, after excludes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FolderScan {
    pub files: Vec<FileEntry>,
    pub excluded: usize,
    /// Cloud-only files (OneDrive "online-only") that would trigger a download.
    pub cloud_only: usize,
    pub unreadable: usize,
}

impl FolderScan {
    pub fn bytes(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }
}

/// `folders\folders.toml` in a backup.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedFolders {
    #[serde(default)]
    pub folders: Vec<SavedFolder>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedFolder {
    pub name: String,
    /// Where it came from, with `%VAR%`s.
    pub path: String,
    /// Subfolder of `folders\` holding the copy.
    pub dir: String,
    pub files: usize,
    pub bytes: u64,
}

impl SavedFolder {
    pub fn target(&self) -> PathBuf {
        PathBuf::from(crate::paths::expand_env(&self.path))
    }
}

pub fn read_saved(backup: &BackupDir) -> Result<SavedFolders> {
    crate::error::read_toml(backup.folders_dir().join("folders.toml"))
}

/// Builds the exclude matcher. Patterns use `\` or `/`; both work.
pub fn exclude_set(patterns: &[String]) -> Result<GlobSet> {
    let mut builder = GlobSetBuilder::new();
    for p in patterns {
        let p = p.replace('\\', "/");
        let glob = GlobBuilder::new(&p)
            .case_insensitive(true)
            .literal_separator(true)
            .build()
            .map_err(|e| Error::msg(format!("bad exclude pattern {p}: {e}")))?;
        builder.add(glob);
    }
    builder
        .build()
        .map_err(|e| Error::msg(format!("bad exclude patterns: {e}")))
}

fn slash(rel: &Path) -> String {
    rel.to_string_lossy().replace('\\', "/")
}

#[cfg(windows)]
fn is_cloud_only(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const RECALL_ON_OPEN: u32 = 0x0004_0000;
    const RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
    const OFFLINE: u32 = 0x0000_1000;
    meta.file_attributes() & (RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS | OFFLINE) != 0
}

#[cfg(not(windows))]
fn is_cloud_only(_: &std::fs::Metadata) -> bool {
    false
}

/// Files Windows makes in every folder by itself (folder icon and name,
/// thumbnail cache). A fresh install has its own, so they are not copied.
fn is_windows_made(name: &std::ffi::OsStr) -> bool {
    let name = name.to_string_lossy();
    name.eq_ignore_ascii_case("desktop.ini") || name.eq_ignore_ascii_case("thumbs.db")
}

/// Lists the files under `root`, skipping excluded paths (a matching folder
/// skips everything in it), cloud-only files and Windows' own folder files.
pub fn scan(root: &Path, exclude: &GlobSet) -> FolderScan {
    let mut out = FolderScan::default();
    let mut walker = walkdir::WalkDir::new(root).follow_links(false).into_iter();
    while let Some(entry) = walker.next() {
        let entry = match entry {
            Ok(e) => e,
            Err(_) => {
                out.unreadable += 1;
                continue;
            }
        };
        let Ok(rel) = entry.path().strip_prefix(root) else {
            continue;
        };
        if rel.as_os_str().is_empty() {
            continue;
        }
        if exclude.is_match(slash(rel)) {
            out.excluded += 1;
            if entry.file_type().is_dir() {
                walker.skip_current_dir();
            }
            continue;
        }
        if !entry.file_type().is_file() || is_windows_made(entry.file_name()) {
            continue;
        }
        match entry.metadata() {
            Ok(meta) if is_cloud_only(&meta) => out.cloud_only += 1,
            Ok(meta) => out.files.push(FileEntry {
                rel: rel.to_path_buf(),
                size: meta.len(),
                modified: meta.modified().ok(),
            }),
            Err(_) => out.unreadable += 1,
        }
    }
    out.files.sort_by(|a, b| a.rel.cmp(&b.rel));
    out
}

/// Whether `target` already holds the same file (same size and time).
fn same_file(target: &Path, entry: &FileEntry) -> bool {
    match std::fs::metadata(target) {
        Ok(m) => {
            m.len() == entry.size
                && match (m.modified().ok(), entry.modified) {
                    (Some(a), Some(b)) => {
                        let diff = if a > b {
                            a.duration_since(b)
                        } else {
                            b.duration_since(a)
                        };
                        // FAT/exFAT drives store times in 2-second steps.
                        diff.map(|d| d.as_secs() <= 2).unwrap_or(false)
                    }
                    _ => true,
                }
        }
        Err(_) => false,
    }
}

/// Copies a file and keeps its modified time.
fn copy_file(from: &Path, to: &Path, modified: Option<SystemTime>) -> Result<()> {
    if let Some(parent) = to.parent() {
        crate::error::create_dir_all(parent)?;
    }
    std::fs::copy(from, to).map_err(|e| Error::io("could not copy", from, e))?;
    if let Some(time) = modified
        && let Ok(file) = std::fs::OpenOptions::new().write(true).open(to)
    {
        let _ = file.set_modified(time);
    }
    Ok(())
}

/// A folder name that is safe as a directory name and unique in `taken`.
fn backup_dir_name(name: &str, taken: &mut BTreeSet<String>) -> String {
    let base: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || " -_.".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let base = base.trim().trim_end_matches('.').to_string();
    let base = if base.is_empty() {
        "Folder".into()
    } else {
        base
    };
    let mut name = base.clone();
    let mut n = 2;
    while !taken.insert(name.to_lowercase()) {
        name = format!("{base} ({n})");
        n += 1;
    }
    name
}

/// Copies files with byte-based progress. Returns (copied, skipped, errors).
fn copy_all(
    ctx: &StepContext,
    jobs: &[(PathBuf, PathBuf, FileEntry)],
    label: &str,
) -> Result<(usize, Vec<String>)> {
    let total: u64 = jobs.iter().map(|(_, _, e)| e.size).sum::<u64>().max(1);
    let mut done_bytes = 0u64;
    let mut copied = 0;
    let mut errors = Vec::new();
    for (i, (from, to, entry)) in jobs.iter().enumerate() {
        ctx.check_cancelled()?;
        if i % 25 == 0 {
            ctx.progress(
                done_bytes as f32 / total as f32,
                format!(
                    "{label} · {} of {}",
                    format_bytes(done_bytes),
                    format_bytes(total)
                ),
            );
        }
        match copy_file(from, to, entry.modified) {
            Ok(()) => copied += 1,
            Err(e) => {
                ctx.log(e.to_string());
                errors.push(e.to_string());
            }
        }
        done_bytes += entry.size;
    }
    Ok((copied, errors))
}

fn error_summary(errors: &[String]) -> Vec<String> {
    let mut out: Vec<String> = errors.iter().take(5).cloned().collect();
    if errors.len() > 5 {
        out.push(format!(
            "…and {} more files couldn't be copied",
            errors.len() - 5
        ));
    }
    out
}

// ---------------------------------------------------------------------------
// Backup step

/// Before reset: copies folders into `<backup>\folders`.
pub struct FoldersBackup {
    backup: BackupDir,
    specs: Vec<FolderSpec>,
    scans: Option<Vec<Option<FolderScan>>>,
}

impl FoldersBackup {
    pub fn new(backup: BackupDir, specs: Vec<FolderSpec>) -> Self {
        FoldersBackup {
            backup,
            specs,
            scans: None,
        }
    }

    pub fn set_backup(&mut self, backup: BackupDir) {
        self.backup = backup;
    }

    /// (name, file count, bytes) per folder that exists, after a preview.
    pub fn summary(&self) -> Vec<(String, usize, u64)> {
        self.specs
            .iter()
            .zip(self.scans.iter().flatten())
            .filter_map(|(spec, scan)| {
                scan.as_ref()
                    .map(|s| (spec.name.clone(), s.files.len(), s.bytes()))
            })
            .collect()
    }

    fn do_scan(&mut self) -> Result<&[Option<FolderScan>]> {
        if self.scans.is_none() {
            let mut scans = Vec::new();
            for spec in &self.specs {
                let root = spec.expanded_path();
                scans.push(if root.is_dir() {
                    Some(scan(&root, &exclude_set(&spec.exclude)?))
                } else {
                    None
                });
            }
            self.scans = Some(scans);
        }
        Ok(self.scans.as_deref().unwrap_or_default())
    }
}

impl Step for FoldersBackup {
    fn title(&self) -> String {
        "Copy folders".into()
    }

    fn preview(&mut self) -> Result<Preview> {
        let specs = self.specs.clone();
        let scans = self.do_scan()?.to_vec();
        let mut items = Vec::new();
        let mut total = 0;
        let mut count = 0;
        for (spec, scan) in specs.iter().zip(&scans) {
            match scan {
                None => items.push(PreviewItem::new(
                    ItemKind::Warning,
                    &spec.name,
                    format!("{} doesn't exist; skipped", spec.expanded_path().display()),
                )),
                Some(s) => {
                    count += 1;
                    total += s.bytes();
                    let mut detail = format!(
                        "{} · {} · {}",
                        plural(s.files.len(), "file"),
                        format_bytes(s.bytes()),
                        spec.path
                    );
                    if s.excluded > 0 {
                        detail.push_str(&format!(" · {} excluded", s.excluded));
                    }
                    items.push(PreviewItem::new(ItemKind::Add, &spec.name, detail));
                    if s.cloud_only > 0 {
                        items.push(PreviewItem::new(
                            ItemKind::Info,
                            format!(
                                "{}: {} online-only",
                                spec.name,
                                plural(s.cloud_only, "file")
                            ),
                            "left out; they're already safe in the cloud",
                        ));
                    }
                }
            }
        }
        if specs.is_empty() {
            items.push(PreviewItem::new(ItemKind::Info, "No folders chosen", ""));
        }
        Ok(Preview {
            summary: format!("{} · {}", plural(count, "folder"), format_bytes(total)),
            items,
        })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        let specs = self.specs.clone();
        let scans = self.do_scan()?.to_vec();
        let base = self.backup.folders_dir();
        crate::error::create_dir_all(&base)?;

        let mut taken = BTreeSet::new();
        let mut saved = Vec::new();
        let mut jobs = Vec::new();
        let mut unchanged = 0;
        for (spec, scan) in specs.iter().zip(&scans) {
            let Some(scan) = scan else { continue };
            let dir = backup_dir_name(&spec.name, &mut taken);
            let root = spec.expanded_path();
            for f in &scan.files {
                let to = base.join(&dir).join(&f.rel);
                // Unchanged since the last backup: skip.
                if same_file(&to, f) {
                    unchanged += 1;
                } else {
                    jobs.push((root.join(&f.rel), to, f.clone()));
                }
            }
            saved.push(SavedFolder {
                name: spec.name.clone(),
                path: crate::paths::contract_env(&root.to_string_lossy()),
                dir,
                files: scan.files.len(),
                bytes: scan.bytes(),
            });
        }
        ctx.log(format!(
            "copying {} ({} unchanged since the last backup)",
            plural(jobs.len(), "file"),
            unchanged
        ));
        let (copied, errors) = copy_all(ctx, &jobs, "Copying folders")?;

        crate::error::write_toml(
            base.join("folders.toml"),
            &SavedFolders {
                folders: saved.clone(),
            },
        )?;
        let bytes: u64 = saved.iter().map(|f| f.bytes).sum();
        let mut manifest = self.backup.manifest_or_new();
        manifest.folders = saved.iter().map(|f| f.name.clone()).collect();
        manifest.folders_bytes = Some(bytes);
        manifest.touch();
        self.backup.write_manifest(&manifest)?;

        ctx.progress(1.0, "Done");
        let mut report = StepReport::new(format!(
            "{} · {} copied · {} unchanged",
            plural(saved.len(), "folder"),
            plural(copied, "file"),
            unchanged
        ));
        report.warnings = error_summary(&errors);
        Ok(report)
    }
}

// ---------------------------------------------------------------------------
// Restore step

/// What to do when a file already exists and differs from the backup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Conflict {
    /// Leave the existing file alone (default).
    #[default]
    Skip,
    /// Rename the existing file to `name (before NewGame+).ext`, then copy.
    KeepBoth,
}

/// `report.pdf` → `report (before NewGame+).pdf`, unique in its folder.
pub fn keep_name(path: &Path) -> PathBuf {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    let mut n = 1;
    loop {
        let suffix = if n == 1 {
            " (before NewGame+)".to_string()
        } else {
            format!(" (before NewGame+ {n})")
        };
        let candidate = path.with_file_name(format!("{stem}{suffix}{ext}"));
        if !candidate.exists() {
            return candidate;
        }
        n += 1;
    }
}

#[derive(Debug, Clone, Default)]
struct RestorePlan {
    new: Vec<(PathBuf, PathBuf, FileEntry)>,
    differ: Vec<(PathBuf, PathBuf, FileEntry)>,
    same: usize,
}

/// After reset: copies folders back to where they came from.
pub struct FoldersRestore {
    backup: BackupDir,
    folders: Vec<SavedFolder>,
    conflict: Conflict,
}

impl FoldersRestore {
    pub fn new(backup: BackupDir, folders: Vec<SavedFolder>, conflict: Conflict) -> Self {
        FoldersRestore {
            backup,
            folders,
            conflict,
        }
    }

    fn plan(&self, folder: &SavedFolder) -> RestorePlan {
        let source = self.backup.folders_dir().join(&folder.dir);
        let target = folder.target();
        let mut plan = RestorePlan::default();
        for f in scan(&source, &GlobSet::empty()).files {
            let to = target.join(&f.rel);
            let from = source.join(&f.rel);
            if !to.exists() {
                plan.new.push((from, to, f));
            } else if same_file(&to, &f) {
                plan.same += 1;
            } else {
                plan.differ.push((from, to, f));
            }
        }
        plan
    }
}

impl Step for FoldersRestore {
    fn title(&self) -> String {
        "Restore folders".into()
    }

    fn preview(&mut self) -> Result<Preview> {
        let mut items = Vec::new();
        let mut differ_total = 0;
        for folder in &self.folders {
            let plan = self.plan(folder);
            differ_total += plan.differ.len();
            let bytes: u64 = plan.new.iter().map(|(_, _, f)| f.size).sum();
            let mut detail = format!(
                "→ {} · {} new ({})",
                folder.target().display(),
                plan.new.len(),
                format_bytes(bytes)
            );
            if plan.same > 0 {
                detail.push_str(&format!(" · {} already there", plan.same));
            }
            items.push(PreviewItem::new(ItemKind::Add, &folder.name, detail));
            if !plan.differ.is_empty() {
                items.push(match self.conflict {
                    Conflict::Skip => PreviewItem::new(
                        ItemKind::Warning,
                        format!("{}: {} {}", folder.name, plural(plan.differ.len(), "file"), if plan.differ.len() == 1 { "differs" } else { "differ" }),
                        "the files on this PC are kept; the backup copies are not restored",
                    ),
                    Conflict::KeepBoth => PreviewItem::new(
                        ItemKind::Change,
                        format!("{}: {} {}", folder.name, plural(plan.differ.len(), "file"), if plan.differ.len() == 1 { "differs" } else { "differ" }),
                        "the files on this PC are renamed to \"… (before NewGame+)\", then the backup copies are restored",
                    ),
                });
            }
        }
        if self.folders.is_empty() {
            items.push(PreviewItem::new(ItemKind::Info, "No folders chosen", ""));
        }
        Ok(Preview {
            summary: format!(
                "{} · {} conflicting",
                plural(self.folders.len(), "folder"),
                plural(differ_total, "file")
            ),
            items,
        })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        let mut jobs = Vec::new();
        let mut same = 0;
        let mut kept_aside = 0;
        let mut skipped = 0;
        let mut errors = Vec::new();
        for folder in &self.folders {
            let plan = self.plan(folder);
            same += plan.same;
            jobs.extend(plan.new);
            for (from, to, f) in plan.differ {
                match self.conflict {
                    Conflict::Skip => skipped += 1,
                    Conflict::KeepBoth => {
                        let aside = keep_name(&to);
                        match std::fs::rename(&to, &aside) {
                            Ok(()) => {
                                ctx.log(format!("kept {} as {}", to.display(), aside.display()));
                                kept_aside += 1;
                                jobs.push((from, to, f));
                            }
                            Err(e) => errors.push(format!("{}: {e}", to.display())),
                        }
                    }
                }
            }
        }
        let (copied, copy_errors) = copy_all(ctx, &jobs, "Restoring folders")?;
        errors.extend(copy_errors);
        ctx.progress(1.0, "Done");
        let mut report = StepReport::new(format!(
            "{} restored · {} already there · {} left as they were",
            plural(copied, "file"),
            same,
            skipped
        ));
        if kept_aside > 0 {
            report.warnings.push(format!(
                "{} on this PC {} kept with \"(before NewGame+)\" in the name",
                plural(kept_aside, "file"),
                if kept_aside == 1 { "was" } else { "were" }
            ));
        }
        report.warnings.extend(error_summary(&errors));
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn ctx_run(step: &mut dyn Step) -> StepReport {
        let (tx, _rx) = std::sync::mpsc::channel();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let log = crate::job::JobLog::none();
        let ctx = StepContext::new(0, &tx, &cancel, &log);
        step.run(&ctx).unwrap()
    }

    #[test]
    fn excludes_skip_whole_folders() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(&root.join("a.txt"), "a");
        write(&root.join("proj/node_modules/x/y.js"), "y");
        write(&root.join("proj/src/main.rs"), "m");
        write(&root.join("My Games/Foo/Cache/c.bin"), "c");
        write(&root.join("desktop.ini"), "[.ShellClassInfo]");
        write(&root.join("proj/src/Thumbs.db"), "t");
        let ex = exclude_set(&[
            r"**\node_modules".to_string(),
            r"My Games\**\Cache".to_string(),
        ])
        .unwrap();
        let s = scan(root, &ex);
        let names: Vec<String> = s.files.iter().map(|f| slash(&f.rel)).collect();
        assert_eq!(names, ["a.txt", "proj/src/main.rs"]);
        assert_eq!(s.excluded, 2);
    }

    #[test]
    fn dir_names_are_safe_and_unique() {
        let mut taken = BTreeSet::new();
        assert_eq!(backup_dir_name("Documents", &mut taken), "Documents");
        assert_eq!(backup_dir_name("documents", &mut taken), "documents (2)");
        assert_eq!(backup_dir_name(r"a:b\c", &mut taken), "a_b_c");
        assert_eq!(backup_dir_name("...", &mut taken), "Folder");
    }

    #[test]
    fn keep_name_never_collides() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("report.pdf");
        assert_eq!(
            keep_name(&f).file_name().unwrap(),
            "report (before NewGame+).pdf"
        );
        write(&dir.path().join("report (before NewGame+).pdf"), "x");
        assert_eq!(
            keep_name(&f).file_name().unwrap(),
            "report (before NewGame+ 2).pdf"
        );
    }

    #[test]
    fn backup_then_restore_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src");
        write(&src.join("notes.txt"), "hello");
        write(&src.join("sub/deep.txt"), "deep");
        write(&src.join("skip.tmp"), "x");
        let backup = BackupDir::new(tmp.path().join("NewGamePlus"));
        let spec = FolderSpec {
            name: "Stuff".into(),
            path: src.to_string_lossy().into(),
            exclude: vec!["*.tmp".into()],
        };

        let mut step = FoldersBackup::new(backup.clone(), vec![spec.clone()]);
        let p = step.preview().unwrap();
        assert_eq!(p.summary, "1 folder · 9 B");
        let report = ctx_run(&mut step);
        assert!(
            report.summary.contains("2 files copied"),
            "{}",
            report.summary
        );
        assert!(backup.folders_dir().join("Stuff/sub/deep.txt").is_file());

        // A second backup copies nothing new.
        let mut again = FoldersBackup::new(backup.clone(), vec![spec]);
        assert!(ctx_run(&mut again).summary.contains("0 files copied"));

        // "Reset": one file gone, one changed by the user.
        fs::remove_file(src.join("sub/deep.txt")).unwrap();
        write(&src.join("notes.txt"), "changed here");
        let saved = read_saved(&backup).unwrap().folders;
        assert_eq!(saved[0].files, 2);

        let mut restore = FoldersRestore::new(backup.clone(), saved.clone(), Conflict::Skip);
        let preview = restore.preview().unwrap();
        assert!(preview.summary.ends_with("1 file conflicting"));
        let report = ctx_run(&mut restore);
        assert!(
            report.summary.starts_with("1 file restored"),
            "{}",
            report.summary
        );
        assert_eq!(
            fs::read_to_string(src.join("sub/deep.txt")).unwrap(),
            "deep"
        );
        assert_eq!(
            fs::read_to_string(src.join("notes.txt")).unwrap(),
            "changed here",
            "never overwritten by default"
        );

        let mut keep = FoldersRestore::new(backup, saved, Conflict::KeepBoth);
        ctx_run(&mut keep);
        assert_eq!(fs::read_to_string(src.join("notes.txt")).unwrap(), "hello");
        assert_eq!(
            fs::read_to_string(src.join("notes (before NewGame+).txt")).unwrap(),
            "changed here",
            "the user's version is kept"
        );
    }
}
