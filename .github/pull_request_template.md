## What this changes

<!-- A short description, and the issue it closes (Closes #123). -->

## How it was tested

<!-- Commands you ran, and for system changes: which Windows build / VM. -->

## Checklist

- [ ] `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace` pass
- [ ] Logic is in `crates/core`, not in the UI crate
- [ ] Every system change has a preview and a working undo
- [ ] Nothing from the "never do" list (PLAN.md 5.5)
- [ ] `CHANGELOG.md` updated under *Unreleased*
- [ ] Screenshot attached (UI changes only)
