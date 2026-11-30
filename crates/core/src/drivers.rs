//! Driver suggestions (PLAN.md 5.6): from the detected hardware to the right
//! download pages in `data/drivers.toml`. NewGame+ opens the pages, and can
//! install a maker's driver app (NVIDIA app, Intel DSA) with winget after a
//! preview. It never installs drivers itself.

use std::sync::OnceLock;

use serde::Deserialize;

use crate::apps::{AppsRestore, SavedApp};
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
    /// The maker's driver app, as a winget ID.
    #[serde(default)]
    pub app: Option<String>,
    /// "winget" or "msstore".
    #[serde(default)]
    pub app_source: Option<String>,
}

impl Link {
    fn saved_app(&self) -> Option<SavedApp> {
        self.app.as_ref().map(|id| SavedApp {
            id: id.clone(),
            name: self.title.clone(),
            source: self.app_source.clone().unwrap_or_else(|| "winget".into()),
        })
    }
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
    #[serde(default)]
    virtual_models: Vec<String>,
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
        let apps = c
            .gpu
            .iter()
            .map(|g| &g.link)
            .chain(c.cpu.iter().map(|r| &r.link));
        for link in apps {
            if let Some(source) = &link.app_source
                && !matches!(source.as_str(), "winget" | "msstore")
            {
                return Err(Error::parse(
                    "drivers.toml",
                    format!("unknown app_source: {source}"),
                ));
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

    fn is_virtual(&self, model: &str) -> bool {
        let model = model.trim().to_lowercase();
        self.virtual_models
            .iter()
            .any(|v| model.starts_with(&v.to_lowercase()))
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
    /// The maker's driver app, installable with winget.
    pub app: Option<SavedApp>,
}

/// The driver apps to offer for these suggestions, each once.
pub fn driver_apps(list: &[Suggestion]) -> Vec<SavedApp> {
    let mut out: Vec<SavedApp> = Vec::new();
    for app in list.iter().filter_map(|s| s.app.as_ref()) {
        if !out.iter().any(|a| a.id.eq_ignore_ascii_case(&app.id)) {
            out.push(app.clone());
        }
    }
    out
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
        app: None,
    }];
    let mut push = |s: Suggestion| {
        if let Some(existing) = out.iter_mut().find(|o| o.url == s.url) {
            // Same page (e.g. AMD graphics and chipset): one entry.
            existing.device = format!("{}, {}", existing.device, s.device);
            existing.detail = format!("{} {}", existing.detail, s.detail);
            existing.urgent |= s.urgent;
            if existing.app.is_none() {
                existing.app = s.app;
            }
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
                app: rule.link.saved_app(),
            }),
            None if gpu.basic_driver => push(Suggestion {
                component: Component::Graphics,
                device: gpu.name.clone(),
                title: cat.windows_update.title.clone(),
                url: cat.windows_update.url.clone(),
                detail: "No graphics driver yet; Windows Update may find one.".into(),
                urgent: true,
                app: None,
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
            app: rule.link.saved_app(),
        });
    }

    // A virtual machine: no maker drivers to get.
    if cat.is_virtual(&hw.pc_model) {
        return out;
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
            app: None,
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
            app: None,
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

/// Installs the makers' driver apps (NVIDIA app, Intel Driver & Support
/// Assistant) with winget. They then install the drivers themselves.
pub struct DriverApps {
    apps: Option<Vec<SavedApp>>,
    inner: Option<AppsRestore>,
}

impl DriverApps {
    /// Detects the hardware when the preview runs.
    pub fn new() -> Self {
        DriverApps {
            apps: None,
            inner: None,
        }
    }

    /// These apps only (the Drivers screen's Install button, tests).
    pub fn with_apps(apps: Vec<SavedApp>) -> Self {
        DriverApps {
            apps: Some(apps),
            inner: None,
        }
    }

    fn apps(&mut self) -> Result<&[SavedApp]> {
        if self.apps.is_none() {
            self.apps = Some(driver_apps(&suggest(&crate::hardware::detect()?)));
        }
        Ok(self.apps.as_deref().unwrap_or_default())
    }

    fn inner(&mut self) -> Result<Option<&mut AppsRestore>> {
        let apps = self.apps()?.to_vec();
        if apps.is_empty() {
            return Ok(None);
        }
        Ok(Some(
            self.inner
                .get_or_insert_with(|| AppsRestore::new(apps, Vec::new())),
        ))
    }
}

impl Default for DriverApps {
    fn default() -> Self {
        Self::new()
    }
}

const NO_WINGET: &str = "winget isn't ready yet, so open the driver pages instead";

impl Step for DriverApps {
    fn title(&self) -> String {
        "Install driver apps".into()
    }

    fn preview(&mut self) -> Result<Preview> {
        let Some(inner) = self.inner()? else {
            return Ok(Preview {
                summary: "No driver app for this hardware; the pages are listed instead".into(),
                items: Vec::new(),
            });
        };
        if crate::apps::winget_version().is_err() {
            return Ok(Preview {
                summary: NO_WINGET.into(),
                items: vec![PreviewItem::new(
                    ItemKind::Warning,
                    "winget is missing",
                    "Update App Installer from the Microsoft Store",
                )],
            });
        }
        let mut preview = inner.preview()?;
        for item in &mut preview.items {
            if item.kind == ItemKind::Add {
                item.detail = format!("{}; it then installs the drivers", item.detail);
            }
        }
        Ok(preview)
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        let Some(inner) = self.inner()? else {
            return Ok(StepReport::new("No driver app needed"));
        };
        if crate::apps::winget_version().is_err() {
            ctx.log("winget is missing; driver apps skipped");
            let mut report = StepReport::new("Driver apps skipped");
            report.warnings.push(NO_WINGET.into());
            return Ok(report);
        }
        inner.run(ctx)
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
        assert!(driver_apps(&list).is_empty(), "AMD has no winget app");
    }

    #[test]
    fn driver_apps_without_apps_change_nothing() {
        let mut step = DriverApps::with_apps(Vec::new());
        let preview = step.preview().unwrap();
        assert!(preview.items.is_empty());
        let (tx, _rx) = std::sync::mpsc::channel();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let log = crate::job::JobLog::none();
        let ctx = StepContext::new(0, &tx, &cancel, &log);
        assert_eq!(step.run(&ctx).unwrap().summary, "No driver app needed");
    }

    #[test]
    fn unknown_app_source_is_rejected() {
        let text = r#"
[windows_update]
title = "x"
url = "x"
[[cpu]]
manufacturer = "a"
vendor = "a"
title = "a"
url = "https://example.com"
app = "a"
app_source = "web"
"#;
        assert!(DriverCatalog::parse(text).is_err());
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
        let apps = driver_apps(&list);
        let ids: Vec<(&str, &str)> = apps
            .iter()
            .map(|a| (a.id.as_str(), a.source.as_str()))
            .collect();
        assert_eq!(
            ids,
            [
                ("XP8CLZL93F5Z4P", "msstore"),
                ("Intel.IntelDriverAndSupportAssistant", "winget")
            ],
            "Intel graphics and chipset share one app"
        );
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
    fn virtual_machines_get_no_maker_page() {
        // What Hyper-V reports; "Microsoft Corporation" is also Surface.
        let hw = Hardware {
            cpu: "AMD Example".into(),
            cpu_maker: "AuthenticAMD".into(),
            board_maker: "Microsoft Corporation".into(),
            board_model: "Virtual Machine".into(),
            pc_maker: "Microsoft Corporation".into(),
            pc_model: "Virtual Machine".into(),
            ..Default::default()
        };
        let list = suggest(&hw);
        let titles: Vec<&str> = list.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles.len(), 2, "{titles:?}");
        assert!(
            list.iter()
                .all(|s| !matches!(s.component, Component::Pc | Component::Motherboard))
        );
        // A real Surface still gets its page.
        let surface = Hardware {
            pc_model: "Surface Laptop 7".into(),
            ..hw
        };
        assert!(
            suggest(&surface)
                .iter()
                .any(|s| s.component == Component::Pc)
        );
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
