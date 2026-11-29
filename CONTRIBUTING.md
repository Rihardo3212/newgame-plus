# Contributing to NewGame+

Thanks for helping! NewGame+ changes real Windows systems, so safety comes first in every contribution.

## Ways to help

- **Report a bug** with the bug report form. Please attach the log from `%LOCALAPPDATA%\NewGamePlus\logs`.
- **Suggest a tweak** with the tweak request form. Link Microsoft docs or another source for the registry key or policy.
- **Share a profile** with the profile submission form.
- **Send a pull request.** For anything larger than a small fix, open an issue first so we can agree on the approach.

## Development setup

You need Windows 11, [Rust](https://rustup.rs/) (stable) and the MSVC build tools.

```powershell
cargo run -p ngplus                                  # run the app
cargo fmt --all                                      # format
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo run -p ngplus --example screenshots            # refresh docs/screenshots
```

CI runs the same checks on every push and pull request.

## Project rules

- **Logic goes in `crates/core`.** `crates/app` only does UI and wiring. Core must not depend on Slint.
- **Preview before run.** Every operation is a step with a preview and a run. Nothing changes the system without a preview first.
- **Never block the UI.** Long jobs run on worker threads and post progress back to the UI.
- **Never delete user files.** Ask before overwriting. Log every action.
- **Data, not code.** Tweaks, debloat lists, presets and driver links live in `data/*.toml`.
- **Every tweak needs a working undo**, a verified source, and a `min_build` / `max_build` range.
- **The "never do" list is final.** No tweaks that disable Windows Update, Defender, UAC, the page file or CPU security mitigations, mass-disable services, or remove the Microsoft Store, App Installer or framework packages. See section 5.5 of [PLAN.md](PLAN.md).
- **Test system changes in a VM**, never on your main PC.
- UI text goes through `@tr()` so it can be translated later.

## Pull requests

- Keep each PR focused on one change.
- Add or update tests for logic in `crates/core`.
- Update `CHANGELOG.md` under *Unreleased*.
- For UI changes, include a screenshot.

By contributing, you agree that your contributions are licensed under the [MIT License](LICENSE).
