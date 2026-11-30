//! Debloat & Optimize (PLAN.md 5.5): from a preset and the profile's
//! `[optimize]` section to a list of tweaks and apps, and the steps that apply
//! them (restore point first) or undo all of them.

use crate::error::Result;
use crate::job::Step;
use crate::profile::OptimizeConfig;
use crate::tweaks::{self, Preset, Tweak};

/// What Debloat & Optimize will do: tweak IDs and Appx package names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OptimizeChoice {
    pub tweaks: Vec<String>,
    pub apps: Vec<String>,
}

/// Every optimization in the catalog (tweaks with a preset).
pub fn optimization_tweaks() -> Vec<&'static Tweak> {
    tweaks::catalog()
        .iter()
        .filter(|t| t.preset.is_some())
        .collect()
}

impl OptimizeChoice {
    /// What a preset ticks, with the profile's `add`, `remove` and
    /// `keep_apps` applied.
    pub fn from_preset(preset: Preset, cfg: &OptimizeConfig) -> OptimizeChoice {
        let removed = |id: &str| cfg.remove.iter().any(|r| r.eq_ignore_ascii_case(id));
        let mut tweaks: Vec<String> = optimization_tweaks()
            .into_iter()
            .filter(|t| t.preset.is_some_and(|p| preset.includes(p)))
            .map(|t| t.id.clone())
            .filter(|id| !removed(id))
            .collect();
        for id in &cfg.add {
            let known = tweaks::find(id).is_some_and(|t| t.preset.is_some());
            if known && !removed(id) && !tweaks.iter().any(|t| t.eq_ignore_ascii_case(id)) {
                tweaks.push(id.clone());
            }
        }
        let apps = crate::debloat::catalog()
            .for_preset(preset, &cfg.keep_apps)
            .into_iter()
            .filter(|id| !removed(id))
            .collect();
        OptimizeChoice { tweaks, apps }
    }

    /// The profile's preset (Recommended if it names none or an unknown one).
    pub fn from_profile(cfg: &OptimizeConfig) -> OptimizeChoice {
        Self::from_preset(profile_preset(cfg), cfg)
    }

    pub fn is_empty(&self) -> bool {
        self.tweaks.is_empty() && self.apps.is_empty()
    }

    /// Restore point, then app removal, then tweaks. The restore point stops
    /// the job if it fails, so nothing changes without a way back.
    pub fn steps(&self) -> Result<Vec<Box<dyn Step>>> {
        let mut steps: Vec<Box<dyn Step>> = Vec::new();
        if self.is_empty() {
            return Ok(steps);
        }
        steps.push(Box::new(crate::restore_point::RestorePointStep));
        if !self.apps.is_empty() {
            steps.push(Box::new(crate::debloat::RemoveApps::new(
                self.apps.clone(),
            )?));
        }
        if !self.tweaks.is_empty() {
            steps.push(Box::new(
                tweaks::SettingsRestore::new(self.tweaks.clone())?.titled("Apply optimizations"),
            ));
        }
        Ok(steps)
    }
}

/// Where one optimization stands on this PC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// Would change; "Balanced → High performance".
    Change(String),
    AlreadyOn,
    /// Can't be used here (wrong build, laptop, missing service ...).
    Unavailable(String),
}

#[derive(Debug, Clone)]
pub struct TweakStatus {
    pub tweak: &'static Tweak,
    pub status: Status,
}

/// Every optimization with its state on `host`. Reads only.
pub fn survey_tweaks(host: &crate::host::Host, build: u32) -> Vec<TweakStatus> {
    optimization_tweaks()
        .into_iter()
        .map(|t| {
            let status = if !t.applies_to(build) {
                Status::Unavailable("not for this Windows version".into())
            } else if let Some(why) = t.unavailable(host) {
                Status::Unavailable(why)
            } else if t.state(host).ok() == Some(tweaks::TweakState::On) {
                Status::AlreadyOn
            } else {
                Status::Change(t.describe_change(host))
            };
            TweakStatus { tweak: t, status }
        })
        .collect()
}

#[derive(Debug, Clone)]
pub struct AppStatus {
    pub app: crate::debloat::DebloatApp,
    pub installed: bool,
}

/// Every removable app and whether it's installed. Reads only.
pub fn survey_apps(appx: &dyn crate::debloat::Appx) -> Result<Vec<AppStatus>> {
    let installed = appx.installed()?;
    Ok(crate::debloat::catalog()
        .apps
        .iter()
        .map(|a| AppStatus {
            app: a.clone(),
            installed: installed
                .iter()
                .any(|p| p.name.eq_ignore_ascii_case(&a.id) && !p.non_removable),
        })
        .collect())
}

/// The preset a profile asks for.
pub fn profile_preset(cfg: &OptimizeConfig) -> Preset {
    Preset::from_name(&cfg.preset).unwrap_or(Preset::Recommended)
}

/// Optimization tweaks in the undo journal (personal settings are left out).
pub fn applied_optimizations(journal: &tweaks::Journal) -> Vec<String> {
    journal
        .applied
        .iter()
        .filter(|a| tweaks::find(&a.id).is_some_and(|t| t.preset.is_some()))
        .map(|a| a.id.clone())
        .collect()
}

/// Whether Undo all has something to do.
pub fn anything_to_undo() -> bool {
    let tweaks = tweaks::Journal::default_path()
        .and_then(|p| tweaks::Journal::load(&p))
        .map(|j| !applied_optimizations(&j).is_empty())
        .unwrap_or(false);
    tweaks || crate::debloat::ReinstallApps::anything_to_undo()
}

/// "Undo all": optimizations back as they were, removed apps reinstalled.
/// Personal settings carried over by After reset are kept.
pub fn undo_all_steps() -> Result<Vec<Box<dyn Step>>> {
    let journal = tweaks::Journal::load(&tweaks::Journal::default_path()?)?;
    let ids = applied_optimizations(&journal);
    Ok(vec![
        Box::new(tweaks::SettingsUndo::new(Some(ids))?.titled("Undo optimizations")),
        Box::new(crate::debloat::ReinstallApps::new(None)?),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_pick_tweaks_and_apps() {
        let cfg = OptimizeConfig::default();
        let light = OptimizeChoice::from_preset(Preset::Light, &cfg);
        assert!(light.apps.is_empty(), "Light removes nothing");
        assert!(light.tweaks.contains(&"advertising_id_off".to_string()));
        assert!(!light.tweaks.contains(&"high_performance".to_string()));

        let rec = OptimizeChoice::from_preset(Preset::Recommended, &cfg);
        assert!(rec.tweaks.contains(&"advertising_id_off".to_string()));
        assert!(rec.tweaks.contains(&"high_performance".to_string()));
        assert!(
            !rec.tweaks.contains(&"diagtrack_off".to_string()),
            "custom only"
        );
        assert!(
            !rec.tweaks.contains(&"dark_mode".to_string()),
            "personal setting"
        );
        assert!(rec.apps.contains(&"Microsoft.Copilot".to_string()));
        assert_eq!(rec, OptimizeChoice::from_profile(&cfg));
    }

    #[test]
    fn profile_add_remove_and_keep() {
        let cfg = OptimizeConfig {
            preset: "recommended".into(),
            add: vec!["diagtrack_off".into(), "dark_mode".into(), "nope".into()],
            remove: vec!["HIGH_PERFORMANCE".into(), "Microsoft.BingNews".into()],
            keep_apps: vec!["Clipchamp.*".into()],
        };
        let c = OptimizeChoice::from_profile(&cfg);
        assert!(c.tweaks.contains(&"diagtrack_off".to_string()));
        assert!(
            !c.tweaks.contains(&"dark_mode".to_string()),
            "not an optimization"
        );
        assert!(!c.tweaks.contains(&"nope".to_string()));
        assert!(!c.tweaks.contains(&"high_performance".to_string()));
        assert!(!c.apps.contains(&"Microsoft.BingNews".to_string()));
        assert!(!c.apps.contains(&"Clipchamp.Clipchamp".to_string()));
        assert!(c.apps.contains(&"Microsoft.Copilot".to_string()));
    }

    #[test]
    fn unknown_preset_falls_back_to_recommended() {
        let cfg = OptimizeConfig {
            preset: "turbo".into(),
            ..Default::default()
        };
        assert_eq!(profile_preset(&cfg), Preset::Recommended);
    }

    #[test]
    fn built_in_and_community_profiles_pass_the_check() {
        let mut all: Vec<(String, String)> = crate::profile::BUILT_IN
            .iter()
            .map(|(n, t)| (n.to_string(), t.to_string()))
            .collect();
        let community =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../profiles/community");
        for entry in std::fs::read_dir(&community).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|e| e == "toml") {
                all.push((
                    path.display().to_string(),
                    std::fs::read_to_string(&path).unwrap(),
                ));
            }
        }
        assert!(all.len() >= 4, "built-in and community profiles found");
        for (name, text) in all {
            let p = crate::profile::Profile::from_toml(&text).unwrap();
            assert_eq!(p.check(), Vec::<String>::new(), "{name}");
        }
    }

    #[test]
    fn survey_reports_each_state() {
        let mut h = crate::host::Host::fake();
        h.is_laptop = true;
        let list = survey_tweaks(&h, 22631);
        let status = |id: &str| {
            list.iter()
                .find(|s| s.tweak.id == id)
                .map(|s| s.status.clone())
                .unwrap()
        };
        assert!(
            matches!(status("recall_off"), Status::Unavailable(_)),
            "24H2 only"
        );
        assert!(
            matches!(status("high_performance"), Status::Unavailable(_)),
            "laptop"
        );
        assert_eq!(
            status("advertising_id_off"),
            Status::Change("DisabledByGroupPolicy not set → 1".into())
        );
        let apps =
            survey_apps(&crate::debloat::FakeAppx::default().with("Clipchamp.Clipchamp")).unwrap();
        assert_eq!(apps.iter().filter(|a| a.installed).count(), 1);
    }

    #[test]
    fn undo_all_keeps_personal_settings() {
        let mut journal = tweaks::Journal::default();
        let mut h = crate::host::Host::fake();
        tweaks::apply(&mut h, &mut journal, tweaks::find("dark_mode").unwrap()).unwrap();
        tweaks::apply(&mut h, &mut journal, tweaks::find("recall_off").unwrap()).unwrap();
        assert_eq!(applied_optimizations(&journal), ["recall_off"]);
    }
}
