<div align="center">

<img src="assets/logo.svg" width="88" alt="NewGame+ logo">

# NewGame+

**Fresh Windows. Keep your progress.**

A free, open-source Windows 11 tool that makes reinstalling Windows painless:
back up before you reset, restore everything after, then debloat and keep your PC feeling new.

[![CI](https://github.com/Rihardo3212/newgame-plus/actions/workflows/ci.yml/badge.svg)](https://github.com/Rihardo3212/newgame-plus/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-4ADE80.svg)](LICENSE)
![Platform: Windows 11](https://img.shields.io/badge/platform-Windows%2011-0078D4.svg)
![Rust](https://img.shields.io/badge/rust-2024%20edition-B7410E.svg)

</div>

> [!IMPORTANT]
> **NewGame+ is in early development.** Pre-releases are for testing: try them in a virtual machine or
> Windows Sandbox before trusting them with a real reset. See the [roadmap](#roadmap) for what works so far.

<p align="center">
  <img src="docs/screenshots/home.png" width="820" alt="NewGame+ home screen: Before reset, After reset, Debloat & Optimize and PC Health">
</p>

## What it does

Reinstalling Windows is the best fix for a slow or messy PC, but nobody likes setting everything up again.
NewGame+ turns it into two steps:

1. **Before reset**: save your apps list, game saves, chosen folders and Windows settings to another drive.
2. **After reset**: on the fresh Windows, one click reinstalls your apps, restores your saves and settings, then debloats and optimizes.

| | Feature | How |
|---|---|---|
| 📦 | **Apps** | Everything [winget](https://learn.microsoft.com/windows/package-manager/) can reinstall, plus a list of apps you need to install by hand |
| 🎮 | **Game saves** | Save files for 10,000+ games, found and restored by [Ludusavi](https://github.com/mtkennerly/ludusavi) |
| 🕹️ | **Game folders** | Games on other drives don't need downloading again: Epic installs are re-linked for you, and Steam and GOG get step-by-step instructions for each folder |
| 📁 | **Folders** | Any folders you pick, with exclude patterns; paths work for any username |
| ⚙️ | **Settings** | Dark mode, file extensions, taskbar alignment, mouse acceleration, the Sticky Keys pop-up and more, re-applied after the reset |
| ⚡ | **Debloat & Optimize** | Light / Recommended / Custom presets: remove preinstalled apps, turn off ads, tips, Bing search, Copilot and Recall |
| 🔧 | **Drivers** | Finds your graphics card, processor and motherboard, installs the NVIDIA app or Intel Driver & Support Assistant with winget, and opens the right driver pages (after Windows Update) |
| 🩺 | **PC Health** | Shows what crept in since your fresh install (startup apps, services, tasks, programs), turns it off with one click (always undoable), clears temp files and shader caches, and can check once a week by itself |
| 🧭 | **Reset guide** | Walks you through reinstalling from an ISO, *Reset this PC* or a USB stick, with the right warnings |
| 💾 | **Prepare USB** | Makes a Windows setup USB skip the Microsoft account and privacy screens, make a local account with the name you pick, and open NewGame+ at the first sign-in (you still pick the disk) |

## Principles

- **Preview first.** Every step shows exactly what it will do before it does it.
- **Everything is reversible.** Each tweak stores the previous value; *Undo all* brings it back. A System Restore point is created before optimizing.
- **Your files are safe.** NewGame+ never deletes your files and asks before overwriting anything.
- **Honest optimization.** No "registry speed hacks". It never disables Windows Update, Defender, UAC, the page file or security mitigations. On modern PCs the speed-up comes from fewer background apps, not magic tweaks.
- **Portable.** A single `.exe` that runs straight from your backup drive, no install needed.
- **No telemetry.** The only network calls are the update check, winget and the one-time Ludusavi download.
- **Works for anyone.** Personal choices live in shareable profiles, not in the code.

## Download

Get the latest pre-release from the [Releases](https://github.com/Rihardo3212/newgame-plus/releases) page.
It is a single portable `ngplus.exe`: put it on your backup drive and run it from there.
From v0.8.0 on it updates itself: when a newer version is out, a banner on Home offers it, and the
download is checked against its SHA-256 checksum before the exe is replaced.

> [!NOTE]
> The exe is not code-signed, so Windows SmartScreen may show **"Windows protected your PC"** the first time.
> Click **More info → Run anyway**. Each release includes a `.sha256` checksum so you can verify the download.

**Requirements:** Windows 11 (Windows 10 support ended in October 2025).

## Roadmap

| Phase | What | Status |
|---|---|---|
| 0 | App skeleton: window, navigation, logging, CI | ✅ Done |
| 1 | Apps backup and restore with winget | ✅ Done (v0.2.0) |
| 2 | Game saves with Ludusavi | ✅ Done (v0.3.0) |
| 3 | Folders, settings tweaks with undo, reset guide | ✅ Done (v0.4.0) |
| 4 | Debloat & Optimize presets, restore point, Undo all | ✅ Done (v0.5.0) |
| 5 | Hardware detection and driver suggestions | ✅ Done (v0.6.0) |
| 6 | PC Health snapshots and cleanup | ✅ Done (v0.7.0) |
| 7 | Icon, Settings & About, profile import/export, in-app updater | ✅ Done (v0.8.0) |
| 8 | Prepare USB: setup without the Microsoft account, NewGame+ opens after | ✅ Done (v0.9.0) |
| 9 | Game launchers: Steam library folders and Epic installs come back | ✅ Done (v0.10.0) |
| 10 | Driver apps via winget, scheduled health checks, community profiles, more tweaks | ✅ Done (v0.11.0) |
| 11 | One admin prompt per job, small screens (1024×768), scrolling and layout fixes | ✅ Done (v0.12.0) |
| 12 | Choose single apps, game saves and settings to leave out, with warnings | ✅ Done (v0.13.0) |

The full design is in [PLAN.md](PLAN.md). Screen mockups are in [design/](design/).

<p align="center">
  <img src="docs/screenshots/before-reset.png" width="410" alt="Before reset: pick a drive and what to save">
  <img src="docs/screenshots/ready-to-reset.png" width="410" alt="Ready to reset: reinstall from an ISO, Reset this PC or a USB stick">
</p>
<p align="center">
  <img src="docs/screenshots/after-reset.png" width="410" alt="After reset: pick your backup">
  <img src="docs/screenshots/after-reset-choose.png" width="410" alt="After reset: choose apps, saves, folders and settings to bring back">
</p>
<p align="center">
  <img src="docs/screenshots/debloat-optimize.png" width="410" alt="Debloat & Optimize: Light, Recommended or Custom, with every change shown as current → new">
  <img src="docs/screenshots/drivers.png" width="410" alt="Drivers: the detected hardware and the right download pages">
</p>
<p align="center">
  <img src="docs/screenshots/pc-health.png" width="410" alt="PC Health: new startup apps, services, tasks and programs since the snapshot, disk space and cleanup">
  <img src="docs/screenshots/settings.png" width="410" alt="Settings and about: updates, profiles and credits">
</p>

## Command line

Everything the app does can also run from a terminal. Every command shows a preview first.

```powershell
ngplus backup --to E: --preview        # show what would be saved
ngplus backup --to E:                  # save to E:\NewGamePlus (asks first)
ngplus restore --preview               # finds the backup on any drive
ngplus restore --from E:\NewGamePlus --only apps --yes
ngplus restore --only folders --replace-existing   # keep both when a file differs
ngplus undo --all --preview            # settings NewGame+ changed, back to before
ngplus optimize --preset recommended --preview   # Debloat & Optimize on its own
ngplus optimize --undo-all             # optimizations back, removed apps reinstalled
ngplus drivers                         # your hardware and the driver pages to open
ngplus drivers --install --preview     # the NVIDIA app or Intel DSA, with winget
ngplus health                          # what's new since the last snapshot (read-only)
ngplus health --snapshot               # remember how the PC is now
ngplus health --fix-all --preview      # turn off new startup apps, services and tasks
ngplus health --clean all --preview    # temp files and shader caches
ngplus health --undo-all               # put back what PC Health turned off
ngplus health --weekly on              # check every Sunday (off: --weekly off)
ngplus profile list                    # profiles; also: use <name>, import <file>, export <file>
ngplus profile check my.toml           # before sharing it in profiles/community
ngplus launchers --preview             # games on other drives and how they come back
ngplus launchers --undo                # Epic forgets the games NewGame+ re-linked
ngplus usb --account Alex --preview    # prepare a Windows setup USB (finds it by itself)
ngplus usb --remove                    # make it a normal setup USB again
ngplus update --check                  # is there a newer version?
ngplus update                          # download, check SHA-256, replace the exe
```

The backup can't go on the Windows drive, because a reset wipes it.

## Building from source

You need Windows 11, [Rust](https://rustup.rs/) (stable) and the MSVC build tools
(*Desktop development with C++* in the Visual Studio installer).

```powershell
git clone https://github.com/Rihardo3212/newgame-plus.git
cd newgame-plus
cargo run -p ngplus            # debug build, opens the app
cargo build --release          # target\release\ngplus.exe
cargo test --workspace         # unit and UI navigation tests
```

Project layout:

```
crates/core   all the logic (no UI code)
crates/app    the Slint UI and ngplus.exe
design/       HTML mockups of every screen
docs/         screenshots and docs
```

Logs are written to `%LOCALAPPDATA%\NewGamePlus\logs`.

## Contributing

Bug reports, tweak ideas and profile submissions are welcome. Please read [CONTRIBUTING.md](CONTRIBUTING.md) first.
To report a security problem, see [SECURITY.md](SECURITY.md).

## Works well with

NewGame+ debloats **after** Windows is installed, so every change is visible and reversible, and it also works with *Reset this PC*.
If you prefer a trimmed Windows ISO, [Chris Titus Tech's WinUtil](https://github.com/ChrisTitusTech/winutil) can make one, and NewGame+ works fine on top of it.

## Credits

- [Ludusavi](https://github.com/mtkennerly/ludusavi) by mtkennerly finds and backs up game saves. NewGame+ downloads it on first use; it is not bundled.
- [winget](https://github.com/microsoft/winget-cli) reinstalls apps.
- [Slint](https://slint.dev) powers the UI, used under the Slint Royalty-free License.
- [Inter](https://rsms.me/inter/) and [Space Grotesk](https://github.com/floriankarsten/space-grotesk) fonts, under the SIL Open Font License.

<a href="https://slint.dev"><img alt="Made with Slint" src="https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-dark.svg" height="60"></a>

## License

NewGame+ is released under the [MIT License](LICENSE).
NewGame+ is not affiliated with Microsoft. Windows is a trademark of Microsoft Corporation.
