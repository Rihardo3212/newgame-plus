//! The parts of Windows that tweaks change: the registry, power plans and
//! service start modes. Each sits behind a trait with an in-memory fake, so
//! apply and undo are tested without touching the PC.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::process;
use crate::registry::{FakeRegistry, Hive, RegData, Registry, WinRegistry};

// ---------------------------------------------------------------------------
// Power plans

/// A power plan: its GUID (lowercase) and name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PowerPlan {
    pub guid: String,
    pub name: String,
}

pub trait PowerPlans: Send {
    fn list(&self) -> Result<Vec<PowerPlan>>;
    /// GUID of the active plan, lowercase.
    fn active(&self) -> Result<String>;
    fn set_active(&mut self, guid: &str) -> Result<()>;
    /// For tests, see [`Host::fake_power`].
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        None
    }

    fn name_of(&self, guid: &str) -> String {
        self.list()
            .ok()
            .and_then(|l| l.into_iter().find(|p| p.guid.eq_ignore_ascii_case(guid)))
            .map(|p| p.name)
            .unwrap_or_else(|| guid.to_string())
    }
}

pub fn is_guid(s: &str) -> bool {
    let b = s.as_bytes();
    s.len() == 36
        && b.iter().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => *c == b'-',
            _ => c.is_ascii_hexdigit(),
        })
}

/// Parses `powercfg /list` (any display language): each line with a GUID,
/// the name in parentheses after it, and `*` on the active one.
pub fn parse_powercfg_list(text: &str) -> (Vec<PowerPlan>, Option<String>) {
    let mut plans = Vec::new();
    let mut active = None;
    for line in text.lines() {
        let Some(guid) = line
            .split_whitespace()
            .find(|w| is_guid(w))
            .map(str::to_lowercase)
        else {
            continue;
        };
        let name = match (line.find('('), line.rfind(')')) {
            (Some(a), Some(b)) if b > a => line[a + 1..b].trim().to_string(),
            _ => guid.clone(),
        };
        if line.trim_end().ends_with('*') {
            active = Some(guid.clone());
        }
        plans.push(PowerPlan { guid, name });
    }
    (plans, active)
}

/// Power plans through `powercfg` (no admin needed).
#[derive(Debug, Default)]
pub struct WinPower;

impl WinPower {
    fn query(&self) -> Result<(Vec<PowerPlan>, Option<String>)> {
        let mut cmd = process::command("powercfg");
        cmd.arg("/list");
        let out = process::run(cmd)?;
        if !out.success() {
            return Err(Error::msg("powercfg /list failed"));
        }
        Ok(parse_powercfg_list(&out.stdout))
    }
}

impl PowerPlans for WinPower {
    fn list(&self) -> Result<Vec<PowerPlan>> {
        Ok(self.query()?.0)
    }

    fn active(&self) -> Result<String> {
        self.query()?
            .1
            .ok_or_else(|| Error::msg("no active power plan found"))
    }

    fn set_active(&mut self, guid: &str) -> Result<()> {
        if !is_guid(guid) {
            return Err(Error::msg(format!("not a power plan GUID: {guid}")));
        }
        let mut cmd = process::command("powercfg");
        cmd.args(["/setactive", guid]);
        let out = process::run(cmd)?;
        if out.success() {
            Ok(())
        } else {
            Err(Error::Command {
                program: "powercfg".into(),
                message: process::first_line(&out.stdout)
                    .or(process::first_line(&out.stderr))
                    .unwrap_or("could not switch the power plan")
                    .into(),
            })
        }
    }
}

/// In-memory power plans for tests.
#[derive(Debug, Clone)]
pub struct FakePower {
    pub plans: Vec<PowerPlan>,
    pub active: String,
}

pub const BALANCED: &str = "381b4222-f694-41f0-9685-ff5bb260df2e";
pub const HIGH_PERFORMANCE: &str = "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c";

impl Default for FakePower {
    fn default() -> Self {
        FakePower {
            plans: vec![
                PowerPlan {
                    guid: BALANCED.into(),
                    name: "Balanced".into(),
                },
                PowerPlan {
                    guid: HIGH_PERFORMANCE.into(),
                    name: "High performance".into(),
                },
            ],
            active: BALANCED.into(),
        }
    }
}

impl PowerPlans for FakePower {
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }
    fn list(&self) -> Result<Vec<PowerPlan>> {
        Ok(self.plans.clone())
    }
    fn active(&self) -> Result<String> {
        Ok(self.active.clone())
    }
    fn set_active(&mut self, guid: &str) -> Result<()> {
        if !self.plans.iter().any(|p| p.guid.eq_ignore_ascii_case(guid)) {
            return Err(Error::msg(format!("no power plan {guid}")));
        }
        self.active = guid.to_lowercase();
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Services

/// How a service starts. Only these four are ever set by NewGame+.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartMode {
    Automatic,
    AutomaticDelayed,
    Manual,
    Disabled,
    /// Drivers ("boot" / "system"): never changed.
    Driver,
}

impl fmt::Display for StartMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            StartMode::Automatic => "Automatic",
            StartMode::AutomaticDelayed => "Automatic (delayed)",
            StartMode::Manual => "Manual",
            StartMode::Disabled => "Disabled",
            StartMode::Driver => "Driver",
        })
    }
}

impl StartMode {
    /// From the service's `Start` and `DelayedAutostart` registry values.
    pub fn from_registry(start: u32, delayed: bool) -> StartMode {
        match start {
            2 if delayed => StartMode::AutomaticDelayed,
            2 => StartMode::Automatic,
            3 => StartMode::Manual,
            4 => StartMode::Disabled,
            _ => StartMode::Driver,
        }
    }

    /// The `start=` word for `sc.exe config`.
    fn sc_word(self) -> Option<&'static str> {
        match self {
            StartMode::Automatic => Some("auto"),
            StartMode::AutomaticDelayed => Some("delayed-auto"),
            StartMode::Manual => Some("demand"),
            StartMode::Disabled => Some("disabled"),
            StartMode::Driver => None,
        }
    }
}

pub trait Services: Send {
    /// `None` when there is no such service.
    fn start_mode(&self, name: &str) -> Result<Option<StartMode>>;
    /// Needs admin.
    fn set_start_mode(&mut self, name: &str, mode: StartMode) -> Result<()>;
    /// For tests, see [`Host::fake_services`].
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        None
    }
}

fn service_key(name: &str) -> String {
    format!(r"SYSTEM\CurrentControlSet\Services\{name}")
}

pub(crate) fn valid_service_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
}

/// Services: read from the registry, changed with `sc.exe config`.
#[derive(Debug, Default)]
pub struct WinServices;

impl Services for WinServices {
    fn start_mode(&self, name: &str) -> Result<Option<StartMode>> {
        let reg = WinRegistry;
        let key = service_key(name);
        match reg.get(Hive::LocalMachine, &key, "Start")? {
            Some(RegData::Dword(start)) => {
                let delayed = matches!(
                    reg.get(Hive::LocalMachine, &key, "DelayedAutostart")?,
                    Some(RegData::Dword(1))
                );
                Ok(Some(StartMode::from_registry(start, delayed)))
            }
            _ => Ok(None),
        }
    }

    fn set_start_mode(&mut self, name: &str, mode: StartMode) -> Result<()> {
        let word = mode
            .sc_word()
            .ok_or_else(|| Error::msg("driver services are never changed"))?;
        if !valid_service_name(name) {
            return Err(Error::msg(format!("bad service name {name}")));
        }
        let mut cmd = process::command("sc.exe");
        // sc.exe wants "start=" and the value as two arguments.
        cmd.args(["config", name, "start=", word]);
        let out = process::run(cmd)?;
        if out.success() {
            Ok(())
        } else {
            Err(Error::Command {
                program: "sc.exe".into(),
                message: process::first_line(&out.stdout)
                    .unwrap_or("could not change the service")
                    .into(),
            })
        }
    }
}

/// In-memory services for tests.
#[derive(Debug, Clone, Default)]
pub struct FakeServices {
    pub modes: BTreeMap<String, StartMode>,
}

impl FakeServices {
    pub fn with(mut self, name: &str, mode: StartMode) -> Self {
        self.modes.insert(name.to_lowercase(), mode);
        self
    }
}

impl Services for FakeServices {
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }
    fn start_mode(&self, name: &str) -> Result<Option<StartMode>> {
        Ok(self.modes.get(&name.to_lowercase()).copied())
    }
    fn set_start_mode(&mut self, name: &str, mode: StartMode) -> Result<()> {
        if mode == StartMode::Driver {
            return Err(Error::msg("driver services are never changed"));
        }
        match self.modes.get_mut(&name.to_lowercase()) {
            Some(m) => {
                *m = mode;
                Ok(())
            }
            None => Err(Error::msg(format!("no service {name}"))),
        }
    }
}

// ---------------------------------------------------------------------------
// Everything together

/// What tweaks act on.
pub struct Host {
    pub reg: Box<dyn Registry + Send>,
    pub power: Box<dyn PowerPlans>,
    pub services: Box<dyn Services>,
    pub appx: Box<dyn crate::debloat::Appx>,
    /// Startup entries, services and tasks PC Health turns off.
    pub health: Box<dyn crate::health::HealthSys>,
    /// Laptops keep their power plan (PLAN.md 5.5).
    pub is_laptop: bool,
}

impl Host {
    /// This PC.
    pub fn real() -> Host {
        Host {
            reg: Box::new(WinRegistry),
            power: Box::new(WinPower),
            services: Box::new(WinServices),
            appx: Box::new(crate::debloat::WinAppx),
            health: Box::new(crate::health::WinHealthSys),
            is_laptop: is_laptop(),
        }
    }

    /// Empty fakes, for tests.
    pub fn fake() -> Host {
        Host::with_registry(FakeRegistry::new())
    }

    /// The fake registry, after a test used it.
    pub fn fake_reg(&self) -> &FakeRegistry {
        self.reg
            .as_any()
            .and_then(|a| a.downcast_ref())
            .expect("a fake registry")
    }

    pub fn fake_power(&self) -> &FakePower {
        self.power
            .as_any()
            .and_then(|a| a.downcast_ref())
            .expect("fake power plans")
    }

    pub fn fake_services(&self) -> &FakeServices {
        self.services
            .as_any()
            .and_then(|a| a.downcast_ref())
            .expect("fake services")
    }

    pub fn with_registry(reg: FakeRegistry) -> Host {
        Host {
            reg: Box::new(reg),
            power: Box::new(FakePower::default()),
            services: Box::new(FakeServices::default()),
            appx: Box::new(crate::debloat::FakeAppx::default()),
            health: Box::new(crate::health::FakeHealthSys::default()),
            is_laptop: false,
        }
    }
}

/// Whether this PC has a battery (WMI `Win32_Battery`). Asked once.
pub fn is_laptop() -> bool {
    static LAPTOP: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *LAPTOP.get_or_init(|| {
        #[derive(Deserialize)]
        struct Battery {
            #[serde(rename = "Name")]
            _name: Option<String>,
        }
        let found: Result<Vec<Battery>> =
            process::powershell_json("Get-CimInstance Win32_Battery | Select-Object Name");
        match found {
            Ok(list) => !list.is_empty(),
            Err(e) => {
                tracing::warn!(%e, "battery check failed; assuming a laptop");
                // Unsure: the safe side keeps the power plan alone.
                true
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_powercfg_list_in_any_language() {
        let text = "\nExisting Power Schemes (* Active)\n-----------------------------------\n\
            Power Scheme GUID: 381b4222-f694-41f0-9685-ff5bb260df2e  (Balanced) *\n\
            Energieschema-GUID: 8C5E7FDA-E8BF-4A96-9A85-A6E23A8C635C  (Höchstleistung)\n";
        let (plans, active) = parse_powercfg_list(text);
        assert_eq!(plans.len(), 2);
        assert_eq!(plans[1].guid, HIGH_PERFORMANCE);
        assert_eq!(plans[1].name, "Höchstleistung");
        assert_eq!(active.as_deref(), Some(BALANCED));
    }

    #[test]
    fn guid_check() {
        assert!(is_guid(BALANCED));
        assert!(!is_guid("381b4222-f694-41f0-9685-ff5bb260df2"));
        assert!(!is_guid("381b4222xf694-41f0-9685-ff5bb260df2e"));
    }

    #[test]
    fn start_modes_from_registry() {
        assert_eq!(
            StartMode::from_registry(2, true),
            StartMode::AutomaticDelayed
        );
        assert_eq!(StartMode::from_registry(3, false), StartMode::Manual);
        assert_eq!(StartMode::from_registry(0, false), StartMode::Driver);
        assert!(!valid_service_name("a b"));
        assert!(valid_service_name("DiagTrack"));
    }

    #[test]
    fn reads_this_pc_read_only() {
        // powercfg /list and a service's registry values; nothing is changed.
        let (plans, active) = WinPower.query().unwrap();
        assert!(!plans.is_empty());
        assert!(active.is_some());
        assert!(WinServices.start_mode("EventLog").unwrap().is_some());
        assert!(
            WinServices
                .start_mode("NoSuchServiceNGplus")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn fake_services_refuse_drivers() {
        let mut s = FakeServices::default().with("x", StartMode::Manual);
        assert!(s.set_start_mode("x", StartMode::Driver).is_err());
        s.set_start_mode("X", StartMode::Disabled).unwrap();
        assert_eq!(s.start_mode("x").unwrap(), Some(StartMode::Disabled));
    }
}
