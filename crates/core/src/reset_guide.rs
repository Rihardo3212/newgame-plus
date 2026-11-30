//! "Ready to reset": helps the user reinstall Windows, without doing it for
//! them. Finds Windows ISOs, mounts one and starts its setup, and describes
//! the Windows drive so the right one is picked in setup.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::Deserialize;

use crate::backup_dir::BackupDir;
use crate::error::{Error, Result};
use crate::paths::format_bytes;
use crate::process;

/// Links from `data/tools.toml`.
#[derive(Debug, Clone, Deserialize)]
pub struct Links {
    pub windows_download: String,
    pub recovery_settings: String,
    pub storage_settings: String,
}

pub fn links() -> Links {
    #[derive(Deserialize)]
    struct Tools {
        links: Links,
    }
    toml::from_str::<Tools>(include_str!("../../../data/tools.toml"))
        .expect("data/tools.toml is valid")
        .links
}

/// An `.iso` file that might be Windows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IsoFile {
    pub path: PathBuf,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

impl IsoFile {
    /// Names with "win" in them are most likely Windows.
    pub fn looks_like_windows(&self) -> bool {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase().contains("win"))
            .unwrap_or(false)
    }

    pub fn describe(&self) -> String {
        format!("{} · {}", self.path.display(), format_bytes(self.size))
    }
}

fn isos_in(dir: &Path, depth: usize, out: &mut Vec<IsoFile>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_dir() {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            // Don't wander into system folders on other drives.
            let skip = name.starts_with('$')
                || name.starts_with('.')
                || matches!(
                    name.as_str(),
                    "windows"
                        | "program files"
                        | "program files (x86)"
                        | "programdata"
                        | "system volume information"
                );
            if depth > 0 && !skip {
                isos_in(&path, depth - 1, out);
            }
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("iso"))
        {
            out.push(IsoFile {
                path,
                size: meta.len(),
                modified: meta.modified().ok(),
            });
        }
    }
}

/// Looks for ISOs in the backup folder, Downloads, and the top two levels of
/// every other drive. Windows-looking and newer files come first.
pub fn find_isos(backup: Option<&BackupDir>, drive_letters: &[String]) -> Vec<IsoFile> {
    let mut out = Vec::new();
    if let Some(b) = backup {
        isos_in(b.root(), 1, &mut out);
    }
    if let Ok(home) = std::env::var("USERPROFILE") {
        isos_in(&Path::new(&home).join("Downloads"), 1, &mut out);
    }
    let windows = crate::paths::windows_drive();
    for letter in drive_letters {
        if !letter.eq_ignore_ascii_case(&windows) {
            isos_in(Path::new(&format!("{letter}\\")), 1, &mut out);
        }
    }
    sort_isos(&mut out);
    out
}

fn sort_isos(list: &mut Vec<IsoFile>) {
    list.sort_by(|a, b| {
        b.looks_like_windows()
            .cmp(&a.looks_like_windows())
            .then(b.modified.cmp(&a.modified))
    });
    list.dedup_by(|a, b| a.path == b.path);
}

/// A mounted ISO that holds Windows setup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountedIso {
    pub iso: PathBuf,
    /// "E:"
    pub drive: String,
    pub setup: PathBuf,
    /// setup.exe's file version, e.g. "10.0.26100.1".
    pub version: String,
    pub build: Option<u32>,
}

impl MountedIso {
    pub fn describe(&self) -> String {
        match self.build {
            Some(b) if b >= 22000 => format!("Windows 11 · build {b}"),
            Some(b) => format!("Windows 10 or older · build {b} (NewGame+ needs Windows 11)"),
            None => "Windows setup (version unknown)".into(),
        }
    }
}

/// "10.0.26100.1 (WinBuild.160101.0800)" → 26100
pub fn build_from_version(version: &str) -> Option<u32> {
    version.split(['.', ' ']).nth(2)?.parse().ok()
}

/// Mounts the ISO (or finds where it's already mounted) and checks that it
/// is Windows setup. Mounting only attaches the file as a read-only drive.
pub fn mount_iso(iso: &Path) -> Result<MountedIso> {
    #[derive(Deserialize)]
    struct Out {
        letter: Option<String>,
        version: Option<String>,
        install: bool,
    }
    let script = format!(
        "$path = {iso}
         $img = Get-DiskImage -ImagePath $path
         if (-not $img.Attached) {{ $img = Mount-DiskImage -ImagePath $path -Access ReadOnly -PassThru }}
         $letter = $null
         for ($i = 0; $i -lt 20 -and -not $letter; $i++) {{
           $letter = ($img | Get-Volume -ErrorAction SilentlyContinue).DriveLetter
           if (-not $letter) {{ Start-Sleep -Milliseconds 250 }}
         }}
         $version = $null; $install = $false
         if ($letter) {{
           $setup = \"$($letter):\\setup.exe\"
           if (Test-Path $setup) {{ $version = (Get-Item $setup).VersionInfo.FileVersion }}
           $install = (Test-Path \"$($letter):\\sources\\install.wim\") -or (Test-Path \"$($letter):\\sources\\install.esd\")
         }}
         [pscustomobject]@{{ letter = \"$letter\"; version = $version; install = $install }} | ConvertTo-Json -Compress",
        iso = process::ps_quote(&iso.to_string_lossy())
    );
    let out = process::powershell(&script)?;
    let parsed: Out = serde_json::from_str(out.stdout.trim()).map_err(|_| Error::Command {
        program: "Mount-DiskImage".into(),
        message: process::first_line(&out.stderr)
            .unwrap_or("could not mount the ISO")
            .into(),
    })?;
    let letter = parsed
        .letter
        .filter(|l| !l.is_empty())
        .ok_or_else(|| Error::msg("The ISO was mounted but got no drive letter."))?;
    let drive = format!("{letter}:");
    if !parsed.install {
        return Err(Error::msg(format!(
            "{} is not a Windows installation ISO (no sources\\install.wim).",
            iso.display()
        )));
    }
    let version = parsed.version.unwrap_or_default();
    Ok(MountedIso {
        iso: iso.to_path_buf(),
        setup: PathBuf::from(format!(r"{drive}\setup.exe")),
        build: build_from_version(&version),
        version,
        drive,
    })
}

/// Starts Windows setup from a mounted ISO. Setup asks for admin itself.
pub fn start_setup(mounted: &MountedIso) -> Result<()> {
    if !mounted.setup.is_file() {
        return Err(Error::msg(format!(
            "{} is gone. Mount the ISO again.",
            mounted.setup.display()
        )));
    }
    let script = format!(
        "Start-Process -FilePath {}",
        process::ps_quote(&mounted.setup.to_string_lossy())
    );
    let out = process::powershell(&script)?;
    if out.success() {
        Ok(())
    } else {
        Err(Error::Command {
            program: "setup.exe".into(),
            message: process::first_line(&out.stderr)
                .unwrap_or("could not start setup")
                .into(),
        })
    }
}

/// The physical disk Windows is on.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SystemDisk {
    pub model: String,
    pub size: u64,
    pub number: u32,
    pub bus: String,
}

impl SystemDisk {
    /// "C: · SAMSUNG SSD 980 · 238 GB"
    pub fn describe(&self) -> String {
        format!(
            "{} · {} · {}",
            crate::paths::windows_drive(),
            self.model.trim(),
            format_bytes(self.size)
        )
    }
}

pub fn system_disk() -> Result<SystemDisk> {
    let disks: Vec<SystemDisk> = process::powershell_json(
        "$p = Get-Partition -DriveLetter ($env:SystemDrive.TrimEnd(':'))
         $d = Get-Disk -Number $p.DiskNumber
         [pscustomobject]@{ model = \"$($d.FriendlyName)\"; size = [uint64]$d.Size; number = [uint32]$d.Number; bus = \"$($d.BusType)\" }",
    )?;
    disks
        .into_iter()
        .next()
        .ok_or_else(|| Error::msg("could not find the disk Windows is on"))
}

/// `C:\Windows.old` from the previous install, if it's there.
pub fn windows_old() -> Option<PathBuf> {
    let path = PathBuf::from(format!(r"{}\Windows.old", crate::paths::windows_drive()));
    holds_old_windows(&path).then_some(path)
}

/// Setup can leave an empty `Windows.old` behind even after a clean install
/// on a formatted drive, so only count it when the old system is inside.
fn holds_old_windows(path: &std::path::Path) -> bool {
    path.join("Windows").is_dir() || path.join("Users").is_dir()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_numbers() {
        assert_eq!(
            build_from_version("10.0.26100.1 (WinBuild.160101.0800)"),
            Some(26100)
        );
        assert_eq!(build_from_version("10.0.22631.2861"), Some(22631));
        assert_eq!(build_from_version(""), None);
    }

    #[test]
    fn empty_windows_old_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("Windows.old");
        std::fs::create_dir(&old).unwrap();
        assert!(!holds_old_windows(&old));
        std::fs::create_dir(old.join("Users")).unwrap();
        assert!(holds_old_windows(&old));
    }

    #[test]
    fn finds_and_sorts_isos() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("linux.iso"), b"x").unwrap();
        std::fs::create_dir(root.join("ISO")).unwrap();
        std::fs::write(root.join("ISO").join("Win11_24H2_English_x64.iso"), b"xx").unwrap();
        std::fs::create_dir_all(root.join("a").join("b")).unwrap();
        std::fs::write(root.join("a").join("b").join("deep.iso"), b"x").unwrap();
        std::fs::write(root.join("notes.txt"), b"x").unwrap();

        let mut found = Vec::new();
        isos_in(root, 1, &mut found);
        sort_isos(&mut found);
        let names: Vec<String> = found
            .iter()
            .map(|i| i.path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            names,
            ["Win11_24H2_English_x64.iso", "linux.iso"],
            "too deep is skipped"
        );
        assert!(found[0].looks_like_windows());
    }

    #[test]
    fn links_are_valid() {
        let l = links();
        assert!(l.windows_download.starts_with("https://www.microsoft.com/"));
        assert!(l.recovery_settings.starts_with("ms-settings:"));
    }

    #[test]
    fn finds_the_windows_disk() {
        // Read-only query of this PC.
        let disk = system_disk().unwrap();
        assert!(disk.size > 0);
    }

    #[test]
    fn disk_description() {
        let d = SystemDisk {
            model: "Example SSD ".into(),
            size: 256_060_514_304,
            number: 0,
            bus: "NVMe".into(),
        };
        assert!(d.describe().ends_with("Example SSD · 238 GB"));
    }
}
