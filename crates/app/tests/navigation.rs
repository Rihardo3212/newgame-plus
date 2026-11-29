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
        ("Home", Screen::Home),
    ];
    for (label, screen) in sidebar {
        press(&ui, label);
        assert_eq!(ui.get_current_screen(), screen, "sidebar item {label:?}");
    }

    // "Back to Home" on a placeholder screen returns home.
    press(&ui, "PC Health");
    press(&ui, "Back to Home");
    assert_eq!(ui.get_current_screen(), Screen::Home);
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
