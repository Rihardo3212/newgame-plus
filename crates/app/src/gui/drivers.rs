//! "Drivers": shows the detected hardware and opens driver download pages.

use std::cell::Cell;

use ngplus_core::drivers::{self, Suggestion};
use ngplus_core::hardware::Hardware;
use slint::{ComponentHandle, SharedString};

use super::util::model;
use crate::{AppWindow, DriverRow, DriversState, HwRow};

thread_local! {
    static LOADED: Cell<bool> = const { Cell::new(false) };
}

pub fn init(ui: &AppWindow) {
    let state = ui.global::<DriversState>();
    state.on_open(|url| super::open_url(&url));
    let weak = ui.as_weak();
    state.on_refresh(move || {
        if let Some(ui) = weak.upgrade() {
            detect(&ui);
        }
    });
}

pub fn on_enter(ui: &AppWindow) {
    if !LOADED.get() {
        detect(ui);
    }
}

fn detect(ui: &AppWindow) {
    let state = ui.global::<DriversState>();
    if state.get_loading() {
        return;
    }
    state.set_loading(true);
    state.set_error(SharedString::new());
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let result = ngplus_core::hardware::detect().map_err(|e| e.to_string());
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let state = ui.global::<DriversState>();
            state.set_loading(false);
            let hw = match result {
                Ok(hw) => hw,
                Err(e) => {
                    state.set_error(format!("Couldn't read the hardware: {e}").into());
                    Hardware::default()
                }
            };
            LOADED.set(true);
            state.set_hardware(model(hardware_rows(&hw)));
            state.set_suggestions(model(
                drivers::suggest(&hw).iter().map(suggestion_row).collect(),
            ));
        });
    });
}

pub fn hardware_rows(hw: &Hardware) -> Vec<HwRow> {
    let row = |label: &str, value: String| HwRow {
        label: label.into(),
        value: value.into(),
    };
    let mut rows = Vec::new();
    for gpu in &hw.gpus {
        let value = if gpu.basic_driver {
            format!("{} (no driver yet)", gpu.name)
        } else if gpu.driver_date.is_empty() {
            gpu.name.clone()
        } else {
            format!("{} · driver from {}", gpu.name, gpu.driver_date)
        };
        rows.push(row("Graphics", value));
    }
    if !hw.cpu.is_empty() {
        rows.push(row("Processor", hw.cpu.clone()));
    }
    if !hw.board().is_empty() {
        rows.push(row("Motherboard", hw.board()));
    }
    if !hw.pc_maker.is_empty() {
        let kind = if hw.is_laptop { "Laptop" } else { "PC" };
        rows.push(row(kind, format!("{} {}", hw.pc_maker, hw.pc_model)));
    }
    rows
}

fn suggestion_row(s: &Suggestion) -> DriverRow {
    DriverRow {
        component: s.component.label().into(),
        title: s.title.as_str().into(),
        device: s.device.as_str().into(),
        detail: s.detail.as_str().into(),
        url: s.url.as_str().into(),
        urgent: s.urgent,
    }
}
