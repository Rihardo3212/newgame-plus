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
        ("PC Health", Screen::Health),
        ("Home", Screen::Home),
    ];
    for (label, screen) in sidebar {
        press(&ui, label);
        assert_eq!(ui.get_current_screen(), screen, "sidebar item {label:?}");
    }

    // From Home, the large "After reset" card opens After reset,
    // and "Back to Home" on that screen returns.
    press(&ui, "After reset");
    assert_eq!(ui.get_current_screen(), Screen::AfterReset);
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
