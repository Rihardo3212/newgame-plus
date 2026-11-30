//! Checks that the sidebar and the Home action cards switch screens,
//! using Slint's headless testing backend (no window is opened).

use i_slint_backend_testing::ElementHandle;

slint::include_modules!();

fn press(ui: &AppWindow, label: &str) {
    let element = ElementHandle::find_by_accessible_label(ui, label)
        .next()
        .unwrap_or_else(|| panic!("no element labelled {label:?}"));
    element.invoke_accessible_default_action();
    // `changed` handlers run on the next event-loop tick; advance the mock clock to run them.
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(16));
}

#[test]
fn sidebar_and_home_cards_navigate() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    assert_eq!(ui.get_current_screen(), Screen::Home);

    let sidebar = [
        ("Before reset", Screen::BeforeReset),
        ("After reset", Screen::AfterReset),
        ("Debloat & Optimize", Screen::Debloat),
        ("Drivers", Screen::Drivers),
        ("PC Health", Screen::Health),
        ("About", Screen::Settings),
        ("Home", Screen::Home),
        ("Profile: Default", Screen::Settings),
    ];
    for (label, screen) in sidebar {
        press(&ui, label);
        assert_eq!(ui.get_current_screen(), screen, "sidebar item {label:?}");
    }
}

#[test]
fn health_buttons_call_back() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    let state = ui.global::<HealthState>();
    state.set_has_baseline(true);
    state.set_groups(slint::ModelRc::new(slint::VecModel::from(vec![
        HealthGroup {
            title: "New startup apps".into(),
            count: "1".into(),
            rows: slint::ModelRc::new(slint::VecModel::from(vec![HealthRow {
                label: "Example Launcher".into(),
                detail: "HKCU Run".into(),
                action: "Disable".into(),
            }])),
        },
    ])));
    state.set_cleanup(slint::ModelRc::new(slint::VecModel::from(vec![CleanRow {
        label: "Temp files".into(),
        size: "1 GB".into(),
        checked: true,
        enabled: true,
    }])));
    let calls = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    let sink = calls.clone();
    state.on_act(move |g, r| sink.borrow_mut().push(format!("act {g} {r}")));
    let sink = calls.clone();
    state.on_snapshot(move || sink.borrow_mut().push("snapshot".into()));
    let sink = calls.clone();
    state.on_toggle_clean(move |i| sink.borrow_mut().push(format!("clean {i}")));

    press(&ui, "PC Health");
    press(&ui, "Disable Example Launcher");
    press(&ui, "Take new snapshot");
    press(&ui, "Temp files");
    assert_eq!(*calls.borrow(), ["act 0 0", "snapshot", "clean 0"]);
}

#[test]
fn screen_changes_are_reported() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let sink = seen.clone();
    ui.on_screen_changed(move |screen| sink.borrow_mut().push(screen));

    press(&ui, "PC Health");
    press(&ui, "Home");
    assert_eq!(*seen.borrow(), vec![Screen::Health, Screen::Home]);
}

#[test]
fn debloat_presets_and_rows_call_back() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    let state = ui.global::<DebloatState>();
    let row = OptRow {
        id: "a".into(),
        label: "Example tweak".into(),
        detail: "x → y".into(),
        checked: false,
        enabled: true,
        admin: false,
        warn: "".into(),
    };
    state.set_groups(slint::ModelRc::new(slint::VecModel::from(vec![OptGroup {
        title: "Group".into(),
        count: "0 of 1".into(),
        note: "".into(),
        rows: slint::ModelRc::new(slint::VecModel::from(vec![row])),
    }])));
    let presets = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let sink = presets.clone();
    state.on_set_preset(move |i| sink.borrow_mut().push(i));
    let toggles = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let sink = toggles.clone();
    state.on_toggle(move |g, r| sink.borrow_mut().push((g, r)));

    press(&ui, "Debloat & Optimize");
    press(&ui, "Light");
    press(&ui, "Custom");
    press(&ui, "Example tweak");
    assert_eq!(*presets.borrow(), vec![0, 2]);
    assert_eq!(*toggles.borrow(), vec![(0, 0)]);
}

#[test]
fn prepare_usb_buttons_call_back() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    let ready = ui.global::<ReadyState>();
    ready.set_usb_drive("F: ESD-USB · 28.9 GB".into());
    let calls = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    let sink = calls.clone();
    ready.on_usb_prepare(move || sink.borrow_mut().push("prepare".into()));
    let sink = calls.clone();
    ready.on_usb_confirm(move || sink.borrow_mut().push("confirm".into()));

    ui.global::<BeforeState>().set_stage(3);
    // Nested `if`s are only built once the window is shown.
    ui.show().unwrap();
    press(&ui, "Before reset");
    // The account name typed in the field reaches the state.
    let field = ElementHandle::find_by_accessible_label(&ui, "Windows account name")
        .find(|e| e.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::TextInput))
        .expect("account name field");
    field.set_accessible_value("Alex");
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    assert_eq!(ready.get_usb_account(), "Alex");
    press(&ui, "Prepare USB");
    // The confirm button only shows with a preview.
    ready.set_usb_stage(1);
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    press(&ui, "Confirm the USB change");
    assert_eq!(*calls.borrow(), ["prepare", "confirm"]);
}

#[test]
fn driver_app_install_needs_a_confirm() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    let drivers = ui.global::<DriversState>();
    drivers.set_suggestions(
        std::rc::Rc::new(slint::VecModel::from(vec![
            DriverRow {
                component: "Graphics".into(),
                title: "NVIDIA app".into(),
                app: "XP8CLZL93F5Z4P".into(),
                ..Default::default()
            },
            DriverRow {
                component: "Motherboard".into(),
                title: "MSI support".into(),
                ..Default::default()
            },
        ]))
        .into(),
    );
    let calls = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    let sink = calls.clone();
    drivers.on_install(move |id| sink.borrow_mut().push(id.to_string()));
    let sink = calls.clone();
    drivers.on_confirm_install(move || sink.borrow_mut().push("confirm".into()));

    ui.show().unwrap();
    press(&ui, "Drivers");
    assert!(
        ElementHandle::find_by_accessible_label(&ui, "Install MSI support")
            .next()
            .is_none(),
        "a page without an app has no Install button"
    );
    press(&ui, "Install NVIDIA app");
    drivers.set_install_stage(2);
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    press(&ui, "Confirm install");
    assert_eq!(*calls.borrow(), ["XP8CLZL93F5Z4P", "confirm"]);
}
