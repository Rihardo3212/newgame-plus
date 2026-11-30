//! Facts about the running Windows: version, build, drives.

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::process;

/// Windows version info read from the registry.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowsVersion {
    /// "Windows 11 Pro"
    pub name: String,
    /// "25H2"
    pub display_version: String,
    /// 26200
    pub build: u32,
    /// Update build revision, e.g. 7171
    pub ubr: u32,
    /// "Professional", "Core" (Home), "Enterprise" ...
    pub edition: String,
}

impl WindowsVersion {
    /// "Windows 11 Pro 25H2 (build 26200.7171)"
    pub fn describe(&self) -> String {
        format!(
            "{} {} (build {}.{})",
            self.name, self.display_version, self.build, self.ubr
        )
        .replace("  ", " ")
    }

    /// Home editions can't turn telemetry below "Required" with policies
    /// and have no Group Policy.
    pub fn is_home(&self) -> bool {
        self.edition.eq_ignore_ascii_case("Core") || self.name.contains("Home")
    }
}

/// Reads the Windows version. Never fails: unknown fields stay empty.
pub fn windows_version() -> WindowsVersion {
    #[cfg(windows)]
    {
        use winreg::RegKey;
        use winreg::enums::HKEY_LOCAL_MACHINE;
        let Ok(key) = RegKey::predef(HKEY_LOCAL_MACHINE)
            .open_subkey(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion")
        else {
            return WindowsVersion::default();
        };
        let build: u32 = key
            .get_value::<String, _>("CurrentBuildNumber")
            .ok()
            .and_then(|b| b.parse().ok())
            .unwrap_or(0);
        let mut name: String = key.get_value("ProductName").unwrap_or_default();
        // ProductName still says "Windows 10" on Windows 11.
        if build >= 22000 {
            name = name.replace("Windows 10", "Windows 11");
        }
        WindowsVersion {
            name,
            display_version: key.get_value("DisplayVersion").unwrap_or_default(),
            build,
            ubr: key.get_value::<u32, _>("UBR").unwrap_or(0),
            edition: key.get_value("EditionID").unwrap_or_default(),
        }
    }
    #[cfg(not(windows))]
    {
        WindowsVersion::default()
    }
}

/// This PC's name.
pub fn computer_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into())
}

/// A drive letter and what's on it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Drive {
    /// "D:"
    pub letter: String,
    pub label: String,
    pub kind: DriveKind,
    pub size: u64,
    pub free: u64,
    pub file_system: String,
    /// True for the drive Windows is installed on.
    pub is_windows: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DriveKind {
    Local,
    Removable,
    Network,
    Other,
}

impl Drive {
    /// "D: Games · 1.8 TB · 1.2 TB free"
    pub fn describe(&self) -> String {
        let kind = match self.kind {
            DriveKind::Local => "",
            DriveKind::Removable => " (USB)",
            DriveKind::Network => " (network)",
            DriveKind::Other => "",
        };
        let label = if self.label.is_empty() {
            String::new()
        } else {
            format!(" {}", self.label)
        };
        format!(
            "{}{label}{kind} · {} · {} free",
            self.letter,
            crate::paths::format_bytes(self.size),
            crate::paths::format_bytes(self.free)
        )
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RawDisk {
    #[serde(rename = "DeviceID")]
    device_id: Option<String>,
    drive_type: Option<u32>,
    size: Option<u64>,
    free_space: Option<u64>,
    volume_name: Option<String>,
    file_system: Option<String>,
}

/// Lists drives that have a file system and can be written to (skips empty
/// card readers and every CD/DVD drive, even one with a disc in it).
pub fn list_drives() -> Result<Vec<Drive>> {
    let raw: Vec<RawDisk> = process::powershell_json(
        "Get-CimInstance Win32_LogicalDisk | Select-Object DeviceID,DriveType,Size,FreeSpace,VolumeName,FileSystem",
    )?;
    Ok(drives_from_raw(raw, &crate::paths::windows_drive()))
}

fn drives_from_raw(raw: Vec<RawDisk>, windows_drive: &str) -> Vec<Drive> {
    let mut drives: Vec<Drive> = raw
        .into_iter()
        .filter_map(|d| {
            let letter = d.device_id?.to_ascii_uppercase();
            let size = d.size.unwrap_or(0);
            // 5 = CD/DVD: a Windows install disc has a size too, but a
            // backup can't go there.
            if size == 0 || d.drive_type == Some(5) {
                return None;
            }
            let kind = match d.drive_type.unwrap_or(0) {
                2 => DriveKind::Removable,
                3 => DriveKind::Local,
                4 => DriveKind::Network,
                _ => DriveKind::Other,
            };
            Some(Drive {
                is_windows: letter == windows_drive,
                letter,
                label: d.volume_name.unwrap_or_default(),
                kind,
                size,
                free: d.free_space.unwrap_or(0),
                file_system: d.file_system.unwrap_or_default(),
            })
        })
        .collect();
    drives.sort_by(|a, b| a.letter.cmp(&b.letter));
    drives
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cim_disks() {
        let raw: Vec<RawDisk> = serde_json::from_str(
            r#"[{"DeviceID":"C:","DriveType":3,"Size":250000000000,"FreeSpace":60000000000,"VolumeName":"","FileSystem":"NTFS"},
                {"DeviceID":"E:","DriveType":5,"Size":null,"FreeSpace":null,"VolumeName":null,"FileSystem":null},
                {"DeviceID":"F:","DriveType":5,"Size":6000000000,"FreeSpace":0,"VolumeName":"CCCOMA_X64FRE","FileSystem":"UDF"},
                {"DeviceID":"D:","DriveType":3,"Size":2000000000000,"FreeSpace":1200000000000,"VolumeName":"Games","FileSystem":"NTFS"}]"#,
        )
        .unwrap();
        let drives = drives_from_raw(raw, "C:");
        assert_eq!(drives.len(), 2);
        assert!(drives[0].is_windows);
        assert_eq!(drives[1].letter, "D:");
        assert_eq!(drives[1].describe(), "D: Games · 1.8 TB · 1.1 TB free");
    }

    #[test]
    fn home_edition_detection() {
        let v = WindowsVersion {
            edition: "Core".into(),
            ..Default::default()
        };
        assert!(v.is_home());
    }
}
