//! Driver suggestions (PLAN.md 5.6): from the detected hardware to the right
//! download pages in `data/drivers.toml`. NewGame+ only opens the pages.

use std::sync::OnceLock;

use serde::Deserialize;

use crate::error::{Error, Result};
use crate::hardware::Hardware;
use crate::job::{ItemKind, ManualItem, Preview, PreviewItem, Step, StepContext, StepReport};

const DRIVERS_DATA: &str = include_str!("../../../data/drivers.toml");

#[derive(Debug, Clone, Deserialize)]
pub struct Link {
    pub title: String,
    pub url: String,
    #[serde(default)]
    pub detail: String,
}

#[derive(Debug, Clone, Deserialize)]
struct GpuRule {
    vendor_id: String,
    vendor: String,
    #[serde(flatten)]
    link: Link,
}

#[derive(Debug, Clone, Deserialize)]
struct CpuRule {
    manufacturer: String,
    #[allow(dead_code)]
    vendor: String,
    #[serde(flatten)]
    link: Link,
}

#[derive(Debug, Clone, Deserialize)]
struct Maker {
    name: String,
    names: Vec<String>,
    url: String,
    #[serde(default)]
    boards: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DriverCatalog {
    #[serde(default)]
    placeholder_models: Vec<String>,
    windows_update: Link,
    #[serde(default)]
    gpu: Vec<GpuRule>,
    #[serde(default)]
    cpu: Vec<CpuRule>,
    #[serde(default)]
    maker: Vec<Maker>,
}

impl DriverCatalog {
    pub fn parse(text: &str) -> Result<DriverCatalog> {
        let c: DriverCatalog = toml::from_str(text).map_err(|e| Error::parse("drivers.toml", e))?;
        let links = c
            .gpu
            .iter()
            .map(|g| &g.link.url)
            .chain(c.cpu.iter().map(|r| &r.link.url))
            .chain(c.maker.iter().map(|m| &m.url));
        for url in links {
            if !url.starts_with("https://") {
                return Err(Error::parse("drivers.toml", format!("not https: {url}")));
            }
        }
        Ok(c)
    }

    fn maker_for(&self, reported: &str) -> Option<&Maker> {
        let reported = reported.trim().to_lowercase();
        if reported.is_empty() {
            return None;
        }
        self.maker.iter().find(|m| {
            m.names
                .iter()
                .any(|n| reported.starts_with(&n.to_lowercase()))
        })
    }

    fn is_placeholder(&self, model: &str) -> bool {
        let model = model.trim();
        model.is_empty()
            || self
                .placeholder_models
                .iter()
                .any(|p| p.eq_ignore_ascii_case(model))
    }
}

pub fn catalog() -> &'static DriverCatalog {
    static CATALOG: OnceLock<DriverCatalog> = OnceLock::new();
    CATALOG.get_or_init(|| DriverCatalog::parse(DRIVERS_DATA).expect("data/drivers.toml is valid"))
}

/// What a suggestion is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Component {
    WindowsUpdate,
    Graphics,
    Chipset,
    Motherboard,
    Pc,
}

impl Component {
    pub fn label(self) -> &'static str {
        match self {
            Component::WindowsUpdate => "First",
            Component::Graphics => "Graphics",
            Component::Chipset => "Chipset",
            Component::Motherboard => "Motherboard",
            Component::Pc => "PC maker",
        }
    }
}

/// One page to open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub component: Component,
    /// The hardware it's for, e.g. "AMD Radeon RX 7800 XT".
    pub device: String,
    pub title: String,
    pub url: String,
    pub detail: String,
    /// The device has no proper driver yet.
    pub urgent: bool,
}

/// Driver pages for this hardware: Windows Update first, then graphics,
/// chipset and the motherboard or PC maker. Duplicate URLs are merged.
pub fn suggest(hw: &Hardware) -> Vec<Suggestion> {
    suggest_with(catalog(), hw)
}

fn suggest_with(cat: &DriverCatalog, hw: &Hardware) -> Vec<Suggestion> {
    let mut out = vec![Suggestion {
        component: Component::WindowsUpdate,
        device: String::new(),
        title: cat.windows_update.title.clone(),
        url: cat.windows_update.url.clone(),
        detail: cat.windows_update.detail.clone(),
        urgent: false,
    }];
    let mut push = |s: Suggestion| {
        if let Some(existing) = out.iter_mut().find(|o| o.url == s.url) {
            // Same page (e.g. AMD graphics and chipset): one entry.
            existing.device = format!("{}, {}", existing.device, s.device);
            existing.detail = format!("{} {}", existing.detail, s.detail);
            existing.urgent |= s.urgent;
        } else {
            out.push(s);
        }
    };

    for gpu in &hw.gpus {
        let Some(vendor) = gpu.vendor_id.as_deref() else {
            continue;
        };
        match cat
            .gpu
            .iter()
            .find(|r| r.vendor_id.eq_ignore_ascii_case(vendor))
        {
            Some(rule) => push(Suggestion {
                component: Component::Graphics,
                device: if gpu.basic_driver {
                    format!("{} graphics", rule.vendor)
                } else {
                    gpu.name.clone()
                },
                title: rule.link.title.clone(),
                url: rule.link.url.clone(),
                detail: if gpu.basic_driver {
                    format!("No graphics driver yet. {}", rule.link.detail)
                } else {
                    rule.link.detail.clone()
                },
                urgent: gpu.basic_driver,
            }),
            None if gpu.basic_driver => push(Suggestion {
                component: Component::Graphics,
                device: gpu.name.clone(),
                title: cat.windows_update.title.clone(),
                url: cat.windows_update.url.clone(),
                detail: "No graphics driver yet; Windows Update may find one.".into(),
                urgent: true,
            }),
            None => {}
        }
    }

    if let Some(rule) = cat
        .cpu
        .iter()
        .find(|r| r.manufacturer.eq_ignore_ascii_case(&hw.cpu_maker))
    {
        push(Suggestion {
            component: Component::Chipset,
            device: hw.cpu.clone(),
            title: rule.link.title.clone(),
            url: rule.link.url.clone(),
            detail: rule.link.detail.clone(),
            urgent: false,
        });
    }

    // A brand-name PC or laptop: its maker's page, with the model to search.
    // A self-built PC: the motherboard maker's page.
    let pc = cat
        .maker_for(&hw.pc_maker)
        .filter(|_| !cat.is_placeholder(&hw.pc_model));
    let board = cat.maker_for(&hw.board_maker);
    // Same maker for PC and board, and it sells motherboards: self-built.
    let self_built = match (pc, board) {
        (Some(p), Some(b)) => p.name == b.name && p.boards && !hw.is_laptop,
        _ => false,
    };
    if let Some(m) = pc.filter(|_| !self_built) {
        push(Suggestion {
            component: Component::Pc,
            device: format!("{} {}", m.name, hw.pc_model),
            title: format!("{} support", m.name),
            url: m.url.clone(),
            detail: format!(
                "Search for \"{}\" and get the chipset, audio, network and other drivers.",
                hw.pc_model
            ),
            urgent: false,
        });
    } else if let Some(m) = board {
        push(Suggestion {
            component: Component::Motherboard,
            device: format!("{} {}", m.name, hw.board_model),
            title: format!("{} support", m.name),
            url: m.url.clone(),
            detail: format!(
                "Search for \"{}\" for audio, network and Wi-Fi drivers.",
                hw.board_model
            ),
            urgent: false,
        });
    }
    out
}

/// After reset: lists the driver pages to open. Changes nothing.
#[derive(Debug, Default)]
pub struct DriverSuggestions {
    found: Option<Vec<Suggestion>>,
}

impl DriverSuggestions {
    pub fn new() -> Self {
        Self::default()
    }

    /// With hardware already known (tests, or the UI).
    pub fn with_hardware(hw: &Hardware) -> Self {
        DriverSuggestions {
            found: Some(suggest(hw)),
        }
    }

    fn list(&mut self) -> Result<&[Suggestion]> {
        if self.found.is_none() {
            self.found = Some(suggest(&crate::hardware::detect()?));
        }
        Ok(self.found.as_deref().unwrap_or_default())
    }
}

impl Step for DriverSuggestions {
    fn title(&self) -> String {
        "Driver suggestions".into()
    }

    fn preview(&mut self) -> Result<Preview> {
        let list = self.list()?;
        let items = list
            .iter()
            .map(|s| {
                let label = if s.device.is_empty() {
                    s.title.clone()
                } else {
                    format!("{}: {}", s.title, s.device)
                };
                PreviewItem::new(
                    if s.urgent {
                        ItemKind::Warning
                    } else {
                        ItemKind::Manual
                    },
                    label,
                    &s.detail,
                )
            })
            .collect();
        Ok(Preview {
            summary: "Links to the right driver pages, for you to open afterwards".into(),
            items,
        })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        let list = self.list()?.to_vec();
        ctx.log(format!("{} driver pages suggested", list.len()));
        let mut report = StepReport::new("Driver pages listed below");
        report.manual = list
            .into_iter()
            .map(|s| ManualItem {
                name: if s.device.is_empty() {
                    s.title
                } else {
                    format!("{} ({})", s.title, s.device)
                },
                detail: s.detail,
                url: Some(s.url),
            })
            .collect();
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hardware::Gpu;

    fn gpu(name: &str, vendor: &str, basic: bool) -> Gpu {
        Gpu {
            name: name.into(),
            vendor_id: Some(vendor.into()),
            basic_driver: basic,
            ..Default::default()
        }
    }

    fn diy_amd() -> Hardware {
        Hardware {
            gpus: vec![gpu("AMD Radeon Example", "1002", false)],
            cpu: "AMD Ryzen Example".into(),
            cpu_maker: "AuthenticAMD".into(),
            board_maker: "ASUSTeK COMPUTER INC.".into(),
            board_model: "EXAMPLE B550".into(),
            pc_maker: "ASUS".into(),
            pc_model: "System Product Name".into(),
            is_laptop: false,
        }
    }

    #[test]
    fn built_in_catalog_is_valid() {
        let c = catalog();
        assert!(c.gpu.len() >= 3);
        assert!(c.windows_update.url.starts_with("ms-settings:"));
        assert!(DriverCatalog::parse("[windows_update]\ntitle=\"x\"\nurl=\"x\"\n[[maker]]\nname=\"a\"\nnames=[\"a\"]\nurl=\"http://x\"").is_err());
    }

    #[test]
    fn self_built_amd_pc() {
        let list = suggest(&diy_amd());
        let comps: Vec<Component> = list.iter().map(|s| s.component).collect();
        assert_eq!(
            comps,
            [
                Component::WindowsUpdate,
                Component::Graphics,
                Component::Motherboard
            ],
            "AMD graphics and chipset share one page"
        );
        assert!(list[1].device.contains("AMD Ryzen Example"));
        assert!(list[2].detail.contains("EXAMPLE B550"));
        assert!(list[2].url.contains("asus.com"));
    }

    #[test]
    fn nvidia_laptop_with_a_missing_intel_driver() {
        let hw = Hardware {
            gpus: vec![
                gpu("NVIDIA GeForce Example", "10DE", false),
                gpu("Microsoft Basic Display Adapter", "8086", true),
            ],
            cpu: "Intel Core Example".into(),
            cpu_maker: "GenuineIntel".into(),
            board_maker: "LENOVO".into(),
            board_model: "LNVNB161216".into(),
            pc_maker: "LENOVO".into(),
            pc_model: "21AB".into(),
            is_laptop: true,
        };
        let list = suggest(&hw);
        let titles: Vec<&str> = list.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "Windows Update",
                "NVIDIA app",
                "Intel Driver & Support Assistant",
                "Lenovo support"
            ]
        );
        assert!(list[2].urgent, "Intel graphics has no driver yet");
        assert!(list[3].detail.contains("21AB"));
    }

    #[test]
    fn brand_name_desktop_uses_the_pc_model() {
        let hw = Hardware {
            board_maker: "Dell Inc.".into(),
            board_model: "0EXAMPLE".into(),
            pc_maker: "Dell Inc.".into(),
            pc_model: "XPS 8960".into(),
            ..Default::default()
        };
        let list = suggest(&hw);
        assert_eq!(list[1].component, Component::Pc);
        assert!(list[1].detail.contains("XPS 8960"));
    }

    #[test]
    fn unknown_makers_get_windows_update_only() {
        let hw = Hardware {
            gpus: vec![gpu("Some GPU", "1234", false)],
            board_maker: "Nobody".into(),
            ..Default::default()
        };
        assert_eq!(suggest(&hw).len(), 1);
    }

    #[test]
    fn step_preview_and_report() {
        let mut step = DriverSuggestions::with_hardware(&diy_amd());
        let preview = step.preview().unwrap();
        assert_eq!(preview.items.len(), 3);
        assert!(preview.items.iter().all(|i| i.kind == ItemKind::Manual));
        let (tx, _rx) = std::sync::mpsc::channel();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let log = crate::job::JobLog::none();
        let ctx = StepContext::new(0, &tx, &cancel, &log);
        let report = step.run(&ctx).unwrap();
        assert_eq!(report.manual.len(), 3);
        assert!(report.manual.iter().all(|m| m.url.is_some()));
    }
}
