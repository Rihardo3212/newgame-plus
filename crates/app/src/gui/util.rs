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
                        detail: i.detail.as_str().into(),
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
    }
}

/// First few names as chips plus "+N more".
pub fn chips(names: &[String], max: usize) -> (ModelRc<SharedString>, SharedString) {
    let shown = names.iter().take(max);
    let more = if names.len() > max {
        format!("+{} more", names.len() - max).into()
    } else {
        SharedString::new()
    };
    (strings(shown), more)
}
