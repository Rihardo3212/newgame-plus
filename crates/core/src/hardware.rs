//! What's inside this PC (graphics, processor, motherboard, PC maker), read
//! from WMI. Read-only; used for driver suggestions (PLAN.md 5.6).

use serde::{Deserialize, Deserializer, Serialize};

use crate::error::{Error, Result};
use crate::process;

/// A graphics adapter.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gpu {
    pub name: String,
    /// PCI vendor ID, upper case ("10DE"). `None` for virtual adapters.
    pub vendor_id: Option<String>,
    pub driver_version: String,
    /// "2026-10-31", when known.
    pub driver_date: String,
    /// Running on Windows' basic display driver: the real driver is missing.
    pub basic_driver: bool,
}

/// The hardware drivers depend on.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hardware {
    /// Real (PCI) graphics adapters only.
    pub gpus: Vec<Gpu>,
    pub cpu: String,
    /// "AuthenticAMD", "GenuineIntel" ...
    pub cpu_maker: String,
    pub board_maker: String,
    pub board_model: String,
    pub pc_maker: String,
    pub pc_model: String,
    pub is_laptop: bool,
}

impl Hardware {
    /// "ASUS ROG STRIX B550-A GAMING" style motherboard line.
    pub fn board(&self) -> String {
        format!("{} {}", self.board_maker, self.board_model)
            .trim()
            .to_string()
    }
}

/// Raw WMI fields, as PowerShell prints them.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct RawGpu {
    name: Option<String>,
    adapter_compatibility: Option<String>,
    #[serde(rename = "PNPDeviceID")]
    pnp_device_id: Option<String>,
    driver_version: Option<String>,
    driver_date: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct RawMaker {
    name: Option<String>,
    manufacturer: Option<String>,
    product: Option<String>,
    model: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Raw {
    #[serde(deserialize_with = "one_or_many")]
    gpus: Vec<RawGpu>,
    #[serde(deserialize_with = "one_or_many")]
    cpu: Vec<RawMaker>,
    #[serde(deserialize_with = "one_or_many")]
    board: Vec<RawMaker>,
    #[serde(deserialize_with = "one_or_many")]
    system: Vec<RawMaker>,
}

/// PowerShell 5.1 prints a single item as an object, not a list.
fn one_or_many<'de, D, T>(d: D) -> std::result::Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany<T> {
        Many(Vec<T>),
        One(T),
        None,
    }
    Ok(match Option::<OneOrMany<T>>::deserialize(d)? {
        Some(OneOrMany::Many(v)) => v,
        Some(OneOrMany::One(x)) => vec![x],
        Some(OneOrMany::None) | None => Vec::new(),
    })
}

/// `PCI\VEN_1002&DEV_747E&...` → `Some("1002")`. Anything not on PCI
/// (virtual and remote display adapters) → `None`.
pub fn pci_vendor(device_id: &str) -> Option<String> {
    let upper = device_id.to_ascii_uppercase();
    if !upper.starts_with(r"PCI\") {
        return None;
    }
    let at = upper.find("VEN_")? + 4;
    let id = upper.get(at..at + 4)?;
    id.chars()
        .all(|c| c.is_ascii_hexdigit())
        .then(|| id.to_string())
}

fn clean(s: Option<String>) -> String {
    s.unwrap_or_default().trim().to_string()
}

/// Turns the JSON from [`detect`]'s script into [`Hardware`].
fn parse(json: &str, is_laptop: bool) -> Result<Hardware> {
    let raw: Raw = serde_json::from_str(json).map_err(|e| Error::parse("hardware", e))?;
    let gpus = raw
        .gpus
        .into_iter()
        .filter_map(|g| {
            let vendor_id = pci_vendor(g.pnp_device_id.as_deref().unwrap_or(""))?;
            let name = clean(g.name);
            let compat = clean(g.adapter_compatibility);
            // Windows' fallback driver: "Microsoft Basic Display Adapter",
            // made by "(Standard display types)" / Microsoft.
            let basic_driver = name.contains("Basic Display")
                || compat.starts_with('(')
                || compat.eq_ignore_ascii_case("Microsoft");
            Some(Gpu {
                name,
                vendor_id: Some(vendor_id),
                driver_version: clean(g.driver_version),
                driver_date: clean(g.driver_date),
                basic_driver,
            })
        })
        .collect();
    let cpu = raw.cpu.into_iter().next().unwrap_or_default();
    let board = raw.board.into_iter().next().unwrap_or_default();
    let system = raw.system.into_iter().next().unwrap_or_default();
    Ok(Hardware {
        gpus,
        cpu: clean(cpu.name),
        cpu_maker: clean(cpu.manufacturer),
        board_maker: clean(board.manufacturer),
        board_model: clean(board.product),
        pc_maker: clean(system.manufacturer),
        pc_model: clean(system.model),
        is_laptop,
    })
}

/// Reads this PC's hardware. Read-only; takes a second or two.
pub fn detect() -> Result<Hardware> {
    let script = "$o = [pscustomobject]@{
          gpus = @(Get-CimInstance Win32_VideoController | Select-Object Name, AdapterCompatibility, PNPDeviceID, DriverVersion, @{n='DriverDate';e={ if ($_.DriverDate) { $_.DriverDate.ToString('yyyy-MM-dd') } else { '' } }})
          cpu = @(Get-CimInstance Win32_Processor | Select-Object Name, Manufacturer)
          board = @(Get-CimInstance Win32_BaseBoard | Select-Object Manufacturer, Product)
          system = @(Get-CimInstance Win32_ComputerSystem | Select-Object Manufacturer, Model)
        }
        $o | ConvertTo-Json -Compress -Depth 4";
    let out = process::powershell(script)?;
    parse(out.stdout.trim(), crate::host::is_laptop())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Synthetic WMI output in the shape PowerShell 5.1 prints.
    const SAMPLE: &str = r#"{"gpus":[
        {"Name":"Example Virtual Display","AdapterCompatibility":"Example","PNPDeviceID":"ROOT\\DISPLAY\\0000","DriverVersion":"1.0","DriverDate":"2025-01-01"},
        {"Name":"NVIDIA GeForce RTX 4070","AdapterCompatibility":"NVIDIA","PNPDeviceID":"PCI\\VEN_10DE&DEV_2786&SUBSYS_00000000&REV_A1\\4&1","DriverVersion":"32.0.15.6094","DriverDate":"2026-10-01"},
        {"Name":"Microsoft Basic Display Adapter","AdapterCompatibility":"(Standard display types)","PNPDeviceID":"PCI\\VEN_1002&DEV_164E&SUBSYS_0&REV_C1\\4&2","DriverVersion":"10.0.26100.1","DriverDate":"2006-06-21"}],
      "cpu":{"Name":"Example CPU 8-Core Processor   ","Manufacturer":"AuthenticAMD"},
      "board":{"Manufacturer":"Micro-Star International Co., Ltd.","Product":"EXAMPLE B650"},
      "system":{"Manufacturer":"Micro-Star International Co., Ltd.","Model":"MS-7D75"}}"#;

    #[test]
    fn parses_wmi_and_skips_virtual_adapters() {
        let hw = parse(SAMPLE, false).unwrap();
        assert_eq!(hw.gpus.len(), 2, "the virtual display is left out");
        assert_eq!(hw.gpus[0].vendor_id.as_deref(), Some("10DE"));
        assert!(!hw.gpus[0].basic_driver);
        assert!(hw.gpus[1].basic_driver, "no real driver yet");
        assert_eq!(hw.cpu, "Example CPU 8-Core Processor");
        assert_eq!(hw.cpu_maker, "AuthenticAMD");
        assert_eq!(
            hw.board(),
            "Micro-Star International Co., Ltd. EXAMPLE B650"
        );
    }

    #[test]
    fn pci_vendor_ids() {
        assert_eq!(
            pci_vendor(r"PCI\VEN_8086&DEV_A780").as_deref(),
            Some("8086")
        );
        assert_eq!(pci_vendor(r"pci\ven_10de&dev_1").as_deref(), Some("10DE"));
        assert_eq!(pci_vendor(r"ROOT\DISPLAY\0000"), None);
        assert_eq!(pci_vendor(r"PCI\VEN_12"), None);
    }

    #[test]
    fn empty_lists_parse() {
        let hw = parse(r#"{"gpus":[],"cpu":null,"board":[],"system":{}}"#, true).unwrap();
        assert!(hw.gpus.is_empty());
        assert!(hw.is_laptop);
    }

    #[test]
    fn detects_this_pc_read_only() {
        let hw = detect().unwrap();
        assert!(!hw.cpu.is_empty());
    }
}
