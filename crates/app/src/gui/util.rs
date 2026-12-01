//! Small helpers for moving data into Slint models.

use slint::{ModelRc, SharedString, VecModel};

use crate::{CategoryCard, PreviewRow, PreviewSection};
use ngplus_core::job::{ItemKind, Preview};

pub fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}

pub fn strings<I, S>(items: I) -> ModelRc<SharedString>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    model(
        items
            .into_iter()
            .map(|s| SharedString::from(s.as_ref()))
            .collect(),
    )
}

pub fn kind_name(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Add => "add",
        ItemKind::Change => "change",
        ItemKind::Remove => "remove",
        ItemKind::Info => "info",
        ItemKind::Warning => "warning",
        ItemKind::Manual => "manual",
    }
}

/// A preview section for the UI. `result` is the step's preview or the
/// error that stopped it.
pub fn section(title: &str, result: &Result<Preview, String>) -> PreviewSection {
    match result {
        Ok(preview) => PreviewSection {
            title: title.into(),
            summary: preview.summary.as_str().into(),
            rows: model(
                preview
                    .items
                    .iter()
                    .map(|i| PreviewRow {
                        label: i.label.as_str().into(),
                        detail: soft_breaks(&i.detail).into(),
                        kind: kind_name(i.kind).into(),
                        admin: i.needs_admin,
                    })
                    .collect(),
            ),
            error: SharedString::new(),
        },
        Err(e) => PreviewSection {
            title: title.into(),
            summary: SharedString::new(),
            rows: model(Vec::new()),
            error: e.as_str().into(),
        },
    }
}

/// A category card with only the basics filled in.
pub fn card(key: &str, title: &str, available: bool, checked: bool) -> CategoryCard {
    CategoryCard {
        key: key.into(),
        title: title.into(),
        available,
        checked,
        busy: false,
        count: SharedString::new(),
        chips: strings(Vec::<String>::new()),
        more: SharedString::new(),
        note: if available {
            SharedString::new()
        } else {
            "Coming in a later update".into()
        },
        warn: SharedString::new(),
        error: SharedString::new(),
        can_open: false,
        open: false,
    }
}

/// First few names as chips plus "+N more".
pub fn chips(names: &[String], max: usize) -> (ModelRc<SharedString>, SharedString) {
    let count = fit_chips(names, max, CHIP_BUDGET);
    let more = if names.len() > count {
        format!("+{}", names.len() - count).into()
    } else {
        SharedString::new()
    };
    (strings(names.iter().take(count)), more)
}

/// Roughly how many characters of chips fit on one line of a half-width card.
const CHIP_BUDGET: usize = 34;

/// How many names fit in `budget` characters (each chip costs a few extra
/// for its padding), always at least one.
fn fit_chips(names: &[String], max: usize, budget: usize) -> usize {
    let mut used = 0;
    let mut count = 0;
    for name in names.iter().take(max) {
        used += name.chars().count() + 4;
        if count > 0 && used > budget {
            break;
        }
        count += 1;
    }
    count
}

/// Lets long CamelCase names (registry values such as
/// `DisableTailoredExperiencesWithDiagnosticData`) wrap: an invisible break
/// point goes before each capital inside a word longer than 16 letters.
/// Without it such a word sets how narrow a column can get.
pub fn soft_breaks(text: &str) -> String {
    const ZWSP: char = '\u{200B}';
    let mut out = String::with_capacity(text.len() + 8);
    for (i, word) in text.split(' ').enumerate() {
        if i > 0 {
            out.push(' ');
        }
        if word.chars().count() <= 16 {
            out.push_str(word);
            continue;
        }
        let mut prev_lower = false;
        for c in word.chars() {
            if c.is_uppercase() && prev_lower {
                out.push(ZWSP);
            }
            prev_lower = c.is_lowercase();
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_names_get_break_points() {
        let s = soft_breaks("DisableTailoredExperiences not set \u{2192} 1");
        assert_eq!(
            s,
            "Disable\u{200B}Tailored\u{200B}Experiences not set \u{2192} 1"
        );
        assert_eq!(
            soft_breaks("Balanced \u{2192} High performance"),
            "Balanced \u{2192} High performance"
        );
        assert_eq!(
            soft_breaks("AllowTelemetry"),
            "AllowTelemetry",
            "short words stay"
        );
    }

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn chips_fit_the_budget() {
        let short = names(&["Steam", "Discord", "Firefox", "VLC", "Git"]);
        assert_eq!(fit_chips(&short, 4, 34), 3);
        assert_eq!(fit_chips(&short, 2, 34), 2, "never more than max");
        let long = names(&["A very long application name here", "Steam"]);
        assert_eq!(fit_chips(&long, 4, 34), 1, "always shows at least one");
        assert_eq!(fit_chips(&[], 4, 34), 0);
    }
}
