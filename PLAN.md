# NewGame+ — Project Plan

> Fresh Windows, keep your progress.

**NewGame+** (`newgame-plus` repo, `ngplus.exe`) is a free, open-source Windows tool that makes reinstalling Windows painless. Before you reset, it backs up your apps list, game saves, chosen folders and Windows settings to another drive. After the fresh install, one click brings everything back, then **debloats and optimizes** the fresh Windows (with presets and full undo). It also has a **PC Health** tab that shows what has crept into your system since the last fresh install, so you can stay "fresh" longer.

- **Language:** Rust (edition 2024)
- **UI:** Slint
- **Platform:** Windows 11 only (Windows 10 support ended October 2025)
- **Language:** English for v1, translation-ready
- **License:** MIT
- **Distribution:** portable single `.exe` via GitHub Releases

---

## 1. Goals and non-goals

### Goals
- Work for **anyone**, not one specific PC. All personal choices live in shareable **profiles**.
- Simple two-step flow: **Before reset → After reset**.
- **Preview everything** before it happens (dry run). Nothing destructive without confirmation.
- **Portable**: runs straight from the backup drive on a fresh Windows, no install needed.
- Reuse great existing tools instead of rewriting them (**winget** for apps, **Ludusavi** for game saves).

### Non-goals (for now)
- Not a full disk-image backup tool (like Macrium or Windows Backup).
- Does not reinstall Windows itself. (A helper for `autounattend.xml` may come later.)
- Does **not** trim or modify Windows ISOs. That's risky and already well covered by Chris Titus Tech's WinUtil (Win11 Creator). NewGame+ debloats **after** install instead, so every change is visible and reversible, and it also works for "Reset this PC". The README can mention that a WinUtil ISO + NewGame+ work fine together.
- No cloud sync in v1. Backups go to a local drive / folder the user picks.
- No Windows 10, Linux or macOS support.
- No re-linking of installed games to launchers in v1. Only **save files** are backed up; users re-add game folders in Steam/Epic/etc. themselves.

---

## 2. User flow

```mermaid
flowchart LR
    A[Old Windows] -->|Before reset wizard| B[(Backup folder<br/>on HDD / USB)]
    B -->|Ready to reset: ISO / Reset this PC / USB| C[Fresh Windows]
    C -->|After reset wizard| D[Fresh Windows<br/>+ apps, saves, settings<br/>+ debloated and optimized]
    D -->|Weeks later| E[PC Health tab]
    E -->|Shows what crept in| D
```

### Screens
1. **Home** — big buttons: *Before reset*, *After reset*, *Debloat & Optimize*, *PC Health*. Also: profile picker, About, and an **update banner** at the top when a newer version is on GitHub (see 5.10).
2. **Before reset**
   - Pick backup location (drive picker, warns if it's the C: drive).
   - Checklist: **Apps** (found via winget + list of apps winget can't install), **Game saves** (found via Ludusavi), **Folders** (from profile + add custom), **Settings / tweaks**.
   - Preview → Run → progress bars → summary.
   - Ends on the **Ready to reset** screen (see 5.11): three ways to reinstall Windows, with the right warnings for each.
3. **After reset**
   - Pick the backup folder (auto-detect `NewGamePlus/` on all drives).
   - Checklist of what to restore + preview of every action.
   - Steps in order: **create restore point → reinstall apps → restore saves → restore folders → apply settings → debloat & optimize** (preset picker: Light / Recommended / Custom) **→ take health snapshot**.
   - Run → progress per step → summary with "do manually" list (apps not on winget, driver links) and "reboot needed" notice if any tweak requires it.
   - The Debloat & Optimize step can also be opened on its own from Home, for people who just want that part.
4. **PC Health**
   - Compare current system with the snapshot taken after the last restore.
   - Show new startup apps, services, scheduled tasks, installed programs; disk space on C:.
   - One-click disable/remove where safe (with undo).

---

## 3. Architecture

```mermaid
flowchart TB
    subgraph app [app crate - Slint UI]
        UI[Screens .slint] --> VM[Rust glue: callbacks, worker threads]
    end
    subgraph cli [cli - optional, same core]
        CLI[ngplus backup / restore / health]
    end
    subgraph core [core crate - no UI code]
        P[profile] --> J[job runner + dry run]
        J --> AP[apps: winget]
        J --> SV[saves: ludusavi]
        J --> FO[folders: copy]
        J --> TW[tweaks engine: registry, powercfg, appx, services]
        TW --> OP[optimize: presets + debloat]
        J --> HW[hardware + drivers]
        J --> HE[health: snapshots + diff]
    end
    VM --> J
    CLI --> J
```

### Workspace layout
```
newgame-plus/
├─ Cargo.toml              # workspace
├─ crates/
│  ├─ core/                # all logic, no UI dependency
│  │  └─ src/
│  │     ├─ lib.rs
│  │     ├─ profile.rs     # load/save profile TOML
│  │     ├─ backup_dir.rs  # backup folder layout + manifest
│  │     ├─ job.rs         # Step trait, plan/preview/run, progress events
│  │     ├─ apps.rs        # winget export/import, non-winget app scan
│  │     ├─ saves.rs       # Ludusavi CLI wrapper (--api JSON)
│  │     ├─ folders.rs     # folder copy with progress
│  │     ├─ tweaks.rs      # tweak engine: apply/undo for every tweak kind
│  │     ├─ optimize.rs    # presets, debloat app list, restore point
│  │     ├─ hardware.rs    # WMI: GPU, CPU, motherboard
│  │     ├─ drivers.rs     # match hardware -> driver suggestions
│  │     ├─ health.rs      # snapshot + diff
│  │     ├─ elevation.rs   # is_admin, relaunch elevated
│  │     ├─ update.rs      # GitHub release check, download, verify, self-replace
│  │     └─ reset_guide.rs # find/mount Windows ISO, start setup, open Recovery, disk info
│  └─ app/                 # Slint GUI -> ngplus.exe
│     ├─ build.rs          # slint-build + exe icon/manifest
│     ├─ ui/*.slint
│     └─ src/main.rs       # (CLI subcommands also live here via clap)
├─ data/
│  ├─ tweaks.toml          # built-in tweak catalog (settings + optimizations)
│  ├─ debloat.toml         # removable preinstalled apps + protected list
│  ├─ presets.toml         # Light / Recommended tweak + app lists
│  └─ drivers.toml         # vendor -> download page mapping
├─ profiles/
│  └─ default.toml         # example profile
├─ .github/workflows/
│  ├─ ci.yml               # build + clippy + test on windows-latest
│  └─ release.yml          # on tag v*: build release exe, attach to GitHub Release
├─ README.md
├─ LICENSE                 # MIT
└─ CLAUDE.md               # notes for Claude Code (see section 9)
```

### Suggested crates
| Purpose | Crate |
|---|---|
| UI | `slint`, `slint-build` |
| Config / data | `serde`, `toml`, `serde_json` |
| Errors | `anyhow` (app), `thiserror` (core) |
| Registry | `winreg` (or `windows` crate) |
| Hardware / services | `wmi` |
| File walking | `walkdir` |
| CLI args | `clap` |
| Logging | `tracing`, `tracing-subscriber`, `tracing-appender` |
| Time | `chrono` |
| Exe icon + manifest | `winresource` (or `embed-resource`) |
| Self-update | `semver`, `ureq` (HTTP, with rustls), `sha2`, `self-replace` (or `self_update`, which bundles the GitHub part) |

### Threading rule
Long jobs (winget, Ludusavi, copying) run on a **worker thread**. The worker sends progress events through a channel; the UI is updated with `slint::invoke_from_event_loop` / `Weak::upgrade_in_event_loop`. **Never block the Slint event loop.**

---

## 4. Data formats

### Backup folder layout
```
<drive>:\NewGamePlus\
├─ manifest.toml          # created date, PC name, Windows version, ngplus version, what was backed up
├─ profile.toml           # copy of the profile used
├─ apps/
│  ├─ winget.json         # output of `winget export`
│  └─ manual.txt          # installed apps winget can't install (name, publisher, version)
├─ saves/                 # Ludusavi backup folder
├─ folders/<name>/...     # copied custom folders
├─ settings/
│  ├─ tweaks-applied.toml # which tweaks + previous values (for undo)
│  └─ apps-removed.toml   # which preinstalled apps were removed (for reinstall)
├─ tools/
│  └─ ludusavi.exe        # cached copy so restore works offline
├─ snapshots/
│  └─ <date>.json         # health snapshots
└─ logs/
```

### Profile (`profiles/default.toml`)
```toml
name = "Default"
description = "Apps, game saves, Documents and a few common tweaks"

[apps]
use_winget_export = true            # back up everything winget can see
extra = ["Valve.Steam", "Discord.Discord"]   # always install these winget IDs
skip  = []                           # winget IDs to never reinstall

[saves]
enabled = true                       # use Ludusavi

[[folders]]
name = "Documents"
path = "%USERPROFILE%\\Documents"
exclude = ["My Games\\**\\Cache"]

[tweaks]
enable = ["dark_mode", "show_file_extensions", "taskbar_left"]

[optimize]
preset = "recommended"               # "light" | "recommended" | "custom"
add    = ["visual_effects_performance"]   # extra tweak IDs on top of the preset
remove = ["power_plan_high"]         # tweak IDs from the preset to skip
keep_apps = ["Microsoft.WindowsCalculator"]   # never remove these, even if the preset does
```

### Tweak catalog (`data/tweaks.toml`)
```toml
[[tweak]]
id = "show_file_extensions"
label = "Show file extensions"
category = "Explorer"
hive = "HKCU"
key = 'Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced'
value = "HideFileExt"
type = "dword"
data = 0
needs_admin = false
restart_explorer = true
```
Every tweak stores the **previous value** before changing it, so it can be undone.

Tweaks have a `kind` so one engine handles all of them:
- `registry` — set a value (as above); undo restores the old value or deletes it if it didn't exist.
- `powercfg` — switch power plan; undo switches back to the previous plan GUID.
- `service` — change start mode; undo restores the old start mode.
- `appx` — remove a preinstalled app (see `debloat.toml`); undo = reinstall from the Store via winget (`msstore` source) where possible, otherwise listed as "reinstall manually".
- `command` — run a fixed, reviewed command (only for things with no cleaner option); must define its own undo command.

Extra fields: `needs_admin`, `restart_explorer`, `needs_reboot`, `min_build` / `max_build` (Windows build range where the tweak is known to work), `laptop_ok` (false = skip on laptops), `risk` (`safe` | `moderate`).

### Debloat list (`data/debloat.toml`)
```toml
[[app]]
id = "Microsoft.BingNews"            # Appx package name
label = "Microsoft News"
presets = ["recommended"]

[protected]                          # never removable, not even in Custom
apps = [
  "Microsoft.WindowsStore",
  "Microsoft.DesktopAppInstaller",   # winget lives here!
  "Microsoft.SecHealthUI",           # Windows Security
  "Microsoft.VCLibs*", "Microsoft.UI.Xaml*", "Microsoft.NET.Native*",
]
```

---

## 5. Features in detail

### 5.1 Apps (winget)
- **Backup:** `winget export -o apps\winget.json --accept-source-agreements`.
- Also scan the registry Uninstall keys (`HKLM` + `HKCU`, 32 and 64 bit) for installed programs and write any not matched to a winget package into `manual.txt`, so the user sees what to install by hand.
- **Restore:** check winget exists (on very fresh installs the App Installer may need updating — show a clear message with a link if `winget` is missing). Then `winget import -i apps\winget.json --accept-package-agreements --accept-source-agreements --ignore-unavailable`, plus `profile.apps.extra`, minus `skip`.
- Parse winget output line by line for progress; show per-app status (installed / failed / skipped).
- UI shows a checklist so the user can untick apps before restoring.

### 5.2 Game saves (Ludusavi)
- Ludusavi is a mature Rust tool that knows save locations for 10,000+ games and has a CLI with a JSON `--api` mode.
- **Not bundled.** Find `ludusavi.exe`: next to `ngplus.exe` → in `tools/` of the backup → on PATH → otherwise download it on first use via `winget install -e --id mtkennerly.ludusavi` (ask first, show progress).
- **Backup:** `ludusavi backup --path <backup>\saves --api --force` (use `--preview` for the dry run). Parse JSON to show games found and total size.
- **Restore:** `ludusavi restore --path <backup>\saves --api --force` (`--preview` first).
- Copy `ludusavi.exe` into `tools/` during backup, so restoring saves works even before winget is ready.
- Credit Ludusavi clearly in README and About screen.

### 5.3 Folders
- Copy folders from the profile (plus ones the user adds in the UI) with progress, size estimate, and exclude patterns.
- Expand env vars like `%USERPROFILE%`, `%APPDATA%`, `%LOCALAPPDATA%` so profiles work for any username.
- Restore back to the same (expanded) path; ask before overwriting existing files.

### 5.4 Settings / tweaks
- Catalog in `data/tweaks.toml` (embedded in the exe with `include_str!`, overridable by a file next to the exe).
- Start small and safe: dark mode, show file extensions, show hidden files, taskbar alignment, disable Bing in Start search, disable "suggested" ads/tips.
- Each tweak: preview (current value → new value), apply, undo.
- Tweaks marked `needs_admin` run only when elevated (see 5.8).

### 5.5 Debloat & Optimize
The last step of *After reset*, also available on its own from Home. Inspired by the "2 clicks" feel of tools like Talon, but with **preview and undo for everything**.

**Presets**
| Preset | What it does |
|---|---|
| **Light** | Ads, tips and "suggested" apps off; Bing / web results in Start search off; basic telemetry and advertising ID off |
| **Recommended** | Everything in Light **+** remove preinstalled bloat apps, Copilot and Recall off, Game Mode on, better power plan (desktops only), limit background apps |
| **Custom** | Every tweak and every app as its own checkbox, grouped by category |

**Included optimizations** (all reversible)
- Remove preinstalled bloat apps (`appx` kind): current user via `Remove-AppxPackage`, and the provisioned copy via `Remove-AppxProvisionedPackage -Online` (admin) so it doesn't come back for new users. Start with PowerShell; later can move to the WinRT `PackageManager` API through the `windows` crate.
- Startup junk: disable unneeded startup entries (same code as PC Health).
- Power plan: High Performance on desktops (detect laptops via WMI `Win32_Battery` and skip / keep Balanced). Ultimate Performance as an optional Custom tweak.
- Game Mode on; hardware-accelerated GPU scheduling on (needs reboot, only when the GPU/driver supports it).
- Background apps limited; ads / tips / "suggestions" in Start, Settings, lock screen and Explorer off.
- Telemetry reduced to the minimum the Windows edition allows (on Home/Pro the lowest level is "Required"; say so in the UI instead of pretending it's fully off).
- Copilot and Recall off (where present on that build).
- Optional: visual effects set to "best performance" (Custom only, off by default).

**Never do** (not in any preset, not in Custom either)
- Disable or break Windows Update or Microsoft Defender.
- Disable the page file, CPU security mitigations (Spectre/Meltdown), or UAC.
- Mass-disable services or delete system components / scheduled tasks wholesale.
- Remove the Microsoft Store, App Installer (winget) or framework packages (see protected list).
- Old "registry speed hacks" with no measurable effect.
- Ask the user to add Defender exclusions for the app or the C: drive.

**Safety for this step**
- Create a **System Restore point** first (enable System Restore on C: if it's off, with the user's OK).
- Show the full preview: each tweak with *current → new*, each app to remove.
- Exact registry keys and policies change between Windows builds: research and verify each one before adding it, record `min_build` / `max_build`, and skip tweaks that don't apply to the current build.
- Keep an **Undo all** button (reads `tweaks-applied.toml` + `apps-removed.toml`).
- README must be honest: the speed-up on modern PCs mostly comes from fewer background apps and processes, not from magic tweaks.

### 5.6 Hardware + drivers
- Read via WMI: `Win32_VideoController` (GPU), `Win32_Processor` (CPU), `Win32_BaseBoard` (motherboard maker + model).
- Map vendor → suggestion using `data/drivers.toml` (keep URLs in data, not code, so they're easy to fix):
  - AMD GPU → AMD driver download page; NVIDIA GPU → NVIDIA app / driver page; Intel GPU → Intel Driver & Support Assistant.
  - AMD CPU → AMD chipset drivers; motherboard maker → maker's support page (search URL with model name).
- v1 = **open the right page in the browser** + tell the user what to download. Automatic driver download can come later.
- Always remind: run Windows Update first; it handles most drivers.

### 5.7 PC Health (drift checker)
- **Snapshot** (JSON) contains:
  - Startup items: `HKCU`/`HKLM` `...\CurrentVersion\Run` keys + user/common Startup folders.
  - Services: name, display name, start mode, state (WMI `Win32_Service`).
  - Scheduled tasks (non-Microsoft): via `schtasks /query /fo csv /v` or Task Scheduler COM.
  - Installed programs (Uninstall keys).
  - Free space on C:, size of `%TEMP%`.
- Take a snapshot automatically at the end of *After reset*. User can also take one manually.
- **Diff view:** "New since <date>": grouped list with buttons — *Disable startup item*, *Set service to Manual*, *Open uninstaller*. Everything reversible and logged.
- Extras: clear temp files, clear shader caches (with preview of space freed), warn when C: is below a threshold.
- Warn when Windows Update has brought back removed bloat apps or reset tweaks, with a one-click "re-apply".

### 5.8 Admin / elevation
- The exe runs **as the normal user** (manifest `asInvoker`), because winget and game saves belong to the user.
- Steps that need admin (HKLM tweaks, services) are grouped; the first one in a job relaunches the app elevated (`ngplus.exe elevated-session <pipe> <pid>`), which then does the admin part of every step in that job over a private named pipe and exits when the job ends, so a job asks once. Both ends check the other's process ID.
- Show a shield icon next to steps that need admin.

### 5.9 Safety rules (apply everywhere)
- Every step implements **preview** and **run**. The UI always shows the preview first.
- Never delete user files. Restoring over existing files asks first.
- Log every action to `logs/` in the backup folder and to `%LOCALAPPDATA%\NewGamePlus\logs`.
- Refuse to use the C: drive (or the Windows drive) as the backup location, with a clear explanation.

### 5.10 In-app updates
NewGame+ is often run months apart, right after a fresh install, from an old copy on the backup drive, so it must update itself easily.
- **Check:** at startup, at most once a day, call the GitHub API for the latest release of `newgame-plus` (`/repos/<owner>/newgame-plus/releases/latest`). Compare its tag with the app's version using `semver`. Ignore pre-releases unless the user opts in. No internet or API error → skip silently, never block startup.
- **Show:** a slim banner on Home: "v0.3.0 is available · What's new · Update". *What's new* shows the release notes. No pop-ups.
- **Never during a job:** the Update button is disabled while a backup, restore or optimize job runs.
- **Update:** download `ngplus.exe` and `ngplus.exe.sha256` from the release assets → verify SHA-256 → replace the running exe with `self-replace` → restart into the same screen. Because the app is portable, the exe on the backup drive itself gets updated.
- **Data files** (`tweaks.toml`, `debloat.toml`, `presets.toml`, `drivers.toml`) are embedded in the exe, so an update also refreshes them.
- **Setting:** "Check for updates automatically" (default on) plus a manual "Check now" in Settings/About. Store the last check time in the settings file.
- If the download or checksum fails: keep the current exe untouched and show a clear error with a link to the Releases page.

### 5.11 Ready to reset (reinstall guide)
NewGame+ never reinstalls Windows itself. After a successful backup it shows a **Ready to reset** screen with three ways to do it, best first:

1. **From an ISO, no USB** (recommended when Windows still boots)
   - Look for Windows 11 ISOs in the backup folder, `Downloads` and the root of non-system drives (`*.iso`, then confirm by checking for `sources\install.wim` or `install.esd` after mounting). Let the user browse for one too, and link to Microsoft's Windows 11 download page if none is found.
   - Show the ISO's Windows version/build (read with `dism /Get-WimInfo`) so the user knows whether it's current.
   - **Mount & start setup:** `Mount-DiskImage` (PowerShell) → run `setup.exe` from the mounted drive.
   - Big reminder before starting: in setup choose **Change what to keep → Nothing**.
2. **Reset this PC** (no ISO needed)
   - Button opens `ms-settings:recovery`. Steps shown: *Reset PC → Remove everything → Cloud download*.
   - **Warning in big letters:** leave **"Delete files from all drives"** OFF, because the backup lives on another drive.
3. **USB stick** (cleanest; also works when Windows won't boot)
   - Link to Microsoft's Media Creation Tool.
   - Show the Windows drive's model and size (WMI `Win32_DiskDrive` + partitions) so the user picks the right drive in setup, and say to delete/format only that one.

On every path: show where the backup is and remind the user to start `ngplus.exe` from there after the reset and choose *After reset*.

**After the reinstall:** if `C:\Windows.old` exists, *After reset* and PC Health offer to free that space ("Previous Windows installation"), guiding the user to Windows' own Storage settings rather than deleting it by force.

---

## Decisions made
| Topic | Decision |
|---|---|
| UI | Slint (Royalty-free license with attribution) |
| Windows | Windows 11 only |
| Language | English for v1. Put all UI text through Slint's `@tr()` so translations can be added later |
| Ludusavi | Not bundled; downloaded via winget on first use, cached in the backup's `tools/` |
| ISO trimming | Out of scope (use WinUtil for that); debloat happens after install |
| Game libraries | Not in v1: save files only. Re-linking launchers to installed games is a later idea |
| Updates | In-app updater from GitHub Releases with SHA-256 check (5.10) |
| Reinstalling Windows | Not done by the app. A guide screen offers ISO (mount + setup, "Keep nothing"), Reset this PC (Cloud download) and USB stick (5.11) |
| Settings file | `ngplus-settings.toml` next to the exe (portable), falling back to `%LOCALAPPDATA%\NewGamePlus` if that folder isn't writable |
| Backups | Plain folders (fast, easy to browse); compression maybe later |
| Accounts | Current Windows user only in v1 |
| Telemetry | None. The only network calls are the update check, winget and the Ludusavi download |
| Code signing | None for v1 (README explains the SmartScreen warning) |

---

## 6. Milestones

| Phase | What | Done when |
|---|---|---|
| **0. Scaffold** | Workspace, Slint window with Home + 4 empty screens and navigation, logging, `ci.yml`, README, LICENSE | `cargo build` works on Windows CI; window opens and navigates |
| **1. Apps** | winget backup/restore, manual-install list, preview, progress, CLI `ngplus backup/restore --only apps` | Can export on one PC and reinstall on a fresh Windows VM |
| **2. Game saves** | Ludusavi download on first use, backup/restore with preview, game list in UI | Saves of a test game survive a reset |
| **3. Folders, tweaks + reset guide** | Custom folders with excludes, tweak catalog with undo, elevation helper, Ready to reset screen (5.11) | Tweaks apply and undo correctly; folders restore to the right user path; ISO is found, mounted and setup.exe starts |
| **4. Debloat & Optimize** | Tweak kinds (`powercfg`, `service`, `appx`), debloat list + protected list, presets, restore point, Undo all | On a fresh VM: Recommended preset applies cleanly, then Undo all brings everything back |
| **5. Hardware + drivers** | WMI detection, driver suggestions screen | Correct suggestions on AMD and NVIDIA PCs |
| **6. PC Health** | Snapshots, diff view, actions with undo, cleanup, "bloat came back" warning | Installing a launcher shows up as "new startup item" and can be disabled |
| **7. Polish + release** | Icon, About (credits: Ludusavi, Slint), profiles import/export, `release.yml` with `.sha256` files, in-app updater (5.10), v1.0.0 | Release exe downloads and runs on a fresh Windows; v1.0.0 updates itself to a test v1.0.1 |

The updater can be built earlier (any time after the first GitHub Release exists) so testers always run the latest build.

Later ideas: "Prepare USB" step that adds an `autounattend.xml` to a normal Windows USB (skip Microsoft account / setup screens, launch NewGame+ on first login), more tweaks, community profiles folder, Latvian and other translations, re-linking installed games to launchers (remember Steam library folders, back up/restore Epic's install manifests on C:, guided steps for other launchers), automatic driver downloads, scheduled health checks.

---

## 7. Testing
- Unit tests in `core` for profile parsing, path expansion, diff logic, winget/Ludusavi output parsing (use saved sample outputs as fixtures).
- Manual end-to-end tests in a **Windows VM** (Hyper-V / VirtualBox) with snapshots, so a "fresh Windows" is one click away.
- Windows Sandbox is handy for quick tests, but note it has no winget / Microsoft Store by default.

---

## 8. GitHub setup
- Public repo `newgame-plus`, MIT license.
- **README:** what it does, screenshot, download link, "Windows protected your PC" SmartScreen note (unsigned exe → *More info → Run anyway*), credits.
- **ci.yml:** on push/PR, `windows-latest`: `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test`, `cargo build --release`.
- **release.yml:** on tag `v*`: build release, attach `ngplus.exe`, `ngplus.exe.sha256` (for the updater) and a zip with `profiles/` to the GitHub Release. Release notes come from the tag / changelog and are shown in the app's *What's new*.
- Issue templates: bug report, tweak request, profile submission.
- **Slint license:** use Slint under its free Royalty-free license and meet its attribution condition: show the `AboutSlint` widget on the About screen **and** put the "Made with Slint" badge in the README. Our own code stays MIT.

---

## 9. Notes for Claude Code (copy into `CLAUDE.md`)
- Windows-only project. Build and test with `cargo build`, `cargo clippy -- -D warnings`, `cargo test`.
- Keep **all logic in `crates/core`**; `crates/app` only does UI and wiring. Core must not depend on Slint.
- Every operation is a `Step` with `preview()` and `run()`; nothing runs without a preview first.
- Never block the Slint event loop; run jobs on worker threads and post updates with `invoke_from_event_loop`.
- Shell out to `winget` and `ludusavi` with `std::process::Command`; parse their output and handle "not installed" gracefully.
- Never delete user files. Ask before overwriting. Log every action.
- Keep tweak definitions, debloat lists, presets and driver URLs in `data/*.toml`, not hardcoded.
- Every tweak must have a working undo. Respect the "Never do" list and the protected apps list in section 5.5 — do not add tweaks from it, even if asked by a profile.
- Verify each registry key / policy against current Microsoft docs before adding it; record `min_build` / `max_build`.
- Test Debloat & Optimize only in a VM, never on the developer's main PC.
- The updater must verify the SHA-256 checksum before replacing the exe, never run during a job, and never block startup when offline.
- Work phase by phase (section 6). Finish and verify a phase before starting the next.
