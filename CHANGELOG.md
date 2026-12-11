# Changelog

All notable changes to NewGame+ are listed here.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and the project uses [Semantic Versioning](https://semver.org/).
Versions below 1.0 are pre-releases for testing.

## [Unreleased]

## [0.13.3] - 2026-12-11

### Fixed
- **Apps** said "winget is missing or too old" even with winget installed,
  when the user PATH was saved without `%USERPROFILE%` being expanded (some
  installers do this). NewGame+ now finds winget in
  `%LOCALAPPDATA%\Microsoft\WindowsApps` when PATH can't.

## [0.13.2] - 2026-12-01

### Changed
- **Before reset**: the apps, game saves and settings lists have **All**
  and **None** buttons, and a long list (like 80 games) scrolls inside its
  own box, so the other cards stay in view.
- Less to read at once: an unticked row just says "left out"; the card
  explains once what that means. The name chips hide while the full list is
  open, and each warning on a card gets its own line.

## [0.13.1] - 2026-12-01

### Added
- **Settings** has an **Update** button next to **Check now** when a newer
  version is found, so you don't have to go back to Home to update. The
  download progress shows there too.

## [0.13.0] - 2026-12-01

### Added
- **Before reset** lets you pick single apps, game saves and settings, not
  just whole cards. Click **Choose what to keep** on a card and untick what
  you don't want backed up. NewGame+ remembers your choice for the next
  backup.
- Unticking something shows a warning right there, so nothing is left out
  by accident: an app won't be reinstalled, a game save is lost in the
  reset (unless the game keeps it online), a setting stays off, a folder is
  wiped. The card and the preview list what was left out.

## [0.12.1] - 2026-11-30

Found in a full reset test in a virtual machine (backup, clean reinstall
from USB settings, After reset).

### Fixed
- **After reset** works when winget isn't ready yet. Right after a clean
  install, the Microsoft Store registers winget in the background, which can
  take a while; NewGame+ now asks Windows to register it straight away
  instead of saying winget is missing.
- Epic games on a second drive are re-linked even when that drive got a new
  letter after the reinstall (for example G: became D:). NewGame+ finds the
  same folder on the other drives and points Epic's records at it.
- **Before reset** no longer offers a CD/DVD drive (such as the Windows
  install disc) as the backup drive.
- Microsoft Edge, Edge WebView2, OneDrive and .NET Native frameworks are no
  longer saved as apps to reinstall; Windows 11 already has them. Backups
  made with older versions are cleaned up the same way when read.
- "Microsoft Windows Application Compatibility…" no longer shows up as an
  app to install by hand (winget cuts its name short).
- The "Your old Windows is still in C:\Windows.old" notice no longer shows
  after a clean install that left an empty `Windows.old` folder.
- `desktop.ini` and `Thumbs.db` are no longer backed up with folders, so
  restoring Documents or Pictures no longer reports them as "1 file differs".

## [0.12.0] - 2026-11-30

### Changed
- A job asks Windows for admin permission **once**. Before, Debloat &
  Optimize could ask up to three times (restore point, apps for new users,
  settings). The admin helper now stays for the whole job and talks to
  NewGame+ over a private named pipe; each side checks that the other is
  the right process, and the helper exits when the job ends. If the prompt
  is declined, the job doesn't ask again.
- The window fits small screens (1024×768, or large display scaling): it
  opens as big as the free part of the screen instead of running off it.
- **Drivers** says when looking at the hardware takes long (the first time
  after Windows is installed it can take a few minutes).

### Fixed
- Pages taller than the window scroll again. Before, the bottom of a long
  page (such as the **Preview** and **Apply** buttons in Debloat &
  Optimize on a small screen) was cut off with no way to reach it.
- Long setting names (like `DisableTailoredExperiencesWithDiagnosticData`)
  wrap instead of pushing the columns past the edge of the window, and
  names that wrap onto two lines no longer overlap the line below.
- The job log lists the settings that needed admin when they are undone,
  and no longer says "applied apply ..." when they are applied.
- Log lines in a terminal no longer show colour codes as text (`←[2m...`)
  in consoles without colour support or when saved to a file.

## [0.11.2] - 2026-11-30

### Fixed
- **Debloat & Optimize**: *No tailored experiences* and *Turn off Recall
  snapshots* (and *No search box suggestions* in Settings) failed with
  "Access is denied" on a normal account. They are policies in your own
  part of the registry, which Windows only lets admins change, so they now
  go through the admin prompt like the others. If someone else's admin
  account answers the prompt, they are refused instead of being set for
  that account. Found by testing on a fresh Windows 11 install in a VM.
- **Undo** of removed apps right after a fresh install: when winget isn't
  there yet, the preview says so and nothing is taken off the list, so a
  later undo can still put the apps back.
- **Undo** no longer waits forever when the Microsoft Store's install queue
  gets stuck: a reinstall that shows no progress for 20 minutes is stopped,
  and the app stays on the list for the next undo.
- **Drivers**: a virtual machine was shown as a Microsoft Surface and got
  the Surface driver page. Virtual machines (Hyper-V, VMware, VirtualBox,
  KVM, QEMU) now get no PC or motherboard page.

## [0.11.1] - 2026-11-30

### Fixed
- **Prepare USB** did nothing on current Windows 11 setup: the answer file
  had no `windowsPE` section, so setup ignored it and showed every screen.
  It now accepts the license in that first part, and the rest runs.
  Found by installing Windows 11 Home (build 26300) in a Hyper-V VM.
- Opening NewGame+ at the first sign-in now starts it instead of running
  it, so the desktop doesn't wait for NewGame+ to close.

### Changed
- **Prepare USB** asks for a Windows account name. The answer file makes
  that local account with no password and signs in to it once by itself,
  because setup now stops at the account step when the Microsoft account
  screens are hidden and no account is given, and gives up if nobody signs
  in after it. Add a password afterwards in
  *Settings → Accounts → Sign-in options*. The name is the only thing you
  type that goes on the stick. `ngplus usb --account NAME` (default: your
  current user name).

## [0.11.0] - 2026-11-30

### Added
- **Driver apps**: the Drivers screen has an **Install** button for the
  NVIDIA app (Microsoft Store) and Intel Driver & Support Assistant
  (winget), with a preview first; the app then installs the drivers. After
  reset installs them too when they fit the PC. AMD Software: Adrenalin
  Edition isn't in winget, so AMD stays a link. `ngplus drivers --install`.
- **Weekly health check** (opt-in, PC Health → *Weekly check*, or
  `ngplus health --weekly on|off`): a scheduled task for your user runs
  every Sunday, or at the next chance if the PC was off. It only reads, and
  opens NewGame+ on PC Health only when something new shows up, once per
  finding. Turning it off removes the task. The task itself never shows up
  as a new scheduled task.
- **Community profiles** in `profiles/community` (Streaming, Minimal), with
  rules for sharing one, and a **Community profiles** link in Settings.
- `ngplus profile check <file>` finds unknown settings, apps and presets,
  and folder paths that only fit one PC. Importing a profile mentions them.
  Every built-in and community profile is checked by the tests.
- Two settings: **No mouse acceleration** ("Enhance pointer precision" off)
  and **No Sticky Keys pop-up from Shift**. Both take effect after signing
  in again and can be undone exactly.

## [0.10.0] - 2026-11-30

### Added
- **Game folders**: games installed on other drives don't need
  downloading again after a reset. With *Game saves*, the backup remembers
  Steam library folders (and the games in them), Epic Games installs and
  GOG GALAXY games that are not on the Windows drive.
- After reset re-links Epic games by itself: their install records are put
  back, so Epic shows them as installed and only checks the files. It never
  overwrites a record that is already there, and waits if the Epic Games
  Launcher is running.
- Steam, GOG GALAXY, the EA app, Ubisoft Connect and Battle.net get exact
  steps in the *Do these yourself* list, with the folder to pick
  (`data/launchers.toml`).
- `ngplus launchers` shows what was found; `ngplus launchers --undo` makes
  Epic forget the games NewGame+ re-linked (their files stay).

## [0.9.0] - 2026-11-30

### Added
- **Prepare USB** on *Ready to reset* (and `ngplus usb`): adds an
  `Autounattend.xml` and a copy of NewGame+ to a Windows setup USB made
  with the Media Creation Tool. Setup then skips the license, Microsoft
  account and privacy screens, copies NewGame+ to the desktop and opens it
  on After reset at the first sign-in. You still choose the disk and create
  a local account; no password or anything personal is stored on the stick.
  An answer file that is already there is renamed, never overwritten, and
  **Remove from USB** puts the stick back as it was. The answer file lives
  in `data/autounattend.xml`.
- `ngplus health --fix-all` turns off everything new that PC Health can fix
  (startup entries, services to Manual, scheduled tasks), like clicking each
  Disable button. Undo with `ngplus health --undo-all`.

### Changed
- Cleanup says how many files were in use and left alone, instead of only
  showing less space freed than expected.

## [0.8.1] - 2026-11-30

### Fixed
- `ngplus.exe` didn't start on a fresh Windows ("VCRUNTIME140.dll was not
  found"). The C runtime is now built into the exe, so it needs nothing
  installed first.
- Windows' own framework packages (App Installer, VCLibs, Windows App
  Runtime, UI.Xaml) are no longer saved as apps to reinstall.
- Drivers: a nameless copy of the graphics card, shown in some virtual
  machines, no longer adds an empty name to the list.

## [0.8.0] - 2026-11-29

### Added
- **Updates from inside the app.** At startup (at most once a day, on a
  worker thread, silent when offline) NewGame+ asks GitHub for a newer
  release. A banner on Home offers it; **What's new** shows the notes.
  **Update** downloads `ngplus.exe` and its `.sha256`, checks the checksum,
  replaces the exe and restarts on the same screen. If anything fails, the
  current exe is left alone. The button is disabled while a job runs.
- **Settings and about** screen (click the profile card or *About* in the
  sidebar): update options (check at startup, include pre-releases, Check
  now), the profiles with **Use**, **Import…** and **Export…**, links to the
  source, releases, issues and log files, and credits for Slint, Ludusavi,
  winget, the Inter and Space Grotesk fonts and Rust.
- App icon in the exe, the taskbar and Explorer.
- Command line: `ngplus update [--check]` and
  `ngplus profile list|use|import|export`.

### Changed
- Importing a profile never overwrites one with the same name; the copy
  gets a number.

## [0.7.0] - 2026-11-29

### Added
- **PC Health** screen. It compares the PC with a snapshot and lists the
  startup apps, automatic services, scheduled tasks and programs that were
  added since, plus removed apps that Windows Update brought back and
  optimizations that were turned off again.
- One-click fixes, each with a preview first and an exact undo from the
  **History** card: **Disable** a startup entry (the registry value is kept
  in `%LOCALAPPDATA%\NewGamePlus\health-changes.toml` and put back exactly),
  **Set to Manual** for a service, **Disable** for a scheduled task,
  **Remove again** for apps that came back and **Re-apply** for
  optimizations. Startup folder shortcuts and programs are only opened,
  never touched. Services that keep Windows updated and safe (Windows
  Update, Defender, Firewall ...) are never offered (`data/health.toml`).
- **Cleanup** of temp files (older than a day) and the DirectX, NVIDIA, AMD
  and Intel shader caches, with sizes shown first. Only files are deleted,
  never the folders, and files in use are skipped.
- The Windows drive's free space, with a warning when it's low.
- After reset ends with **Take a health snapshot**, so PC Health measures
  from the fresh install. Snapshots are kept in
  `%LOCALAPPDATA%\NewGamePlus\snapshots`.
- The Home cards show when the first snapshot was taken and what PC Health
  found.
- `ngplus health` (read-only report), `--snapshot`, `--clean` and
  `--undo-all`.

## [0.6.0] - 2026-11-29

### Added
- **Drivers** screen (new sidebar item): shows the graphics cards,
  processor, motherboard and PC model, and the right download pages to open:
  Windows Update first, then the NVIDIA app, AMD Adrenalin or Intel Driver &
  Support Assistant, AMD or Intel chipset drivers, and the motherboard or PC
  maker's support page with the model to search for. NewGame+ only opens
  the pages; it never installs drivers itself.
- Graphics cards still on Windows' basic display driver are flagged, so the
  missing driver is the first thing to fix after a reset.
- After reset lists the driver pages at the end, in the "do these yourself"
  list, with links (the new **Driver suggestions** card).
- `ngplus drivers` prints the hardware and the pages on the command line.
- The pages live in `data/drivers.toml`, so they're easy to fix when a maker
  moves them.

## [0.5.0] - 2026-11-29

### Added
- **Debloat & Optimize** screen with three presets. **Light** turns off the
  advertising ID, tailored experiences, feedback requests and optional
  diagnostic data. **Recommended** adds web results in Search off, Recall
  snapshots off (24H2 and later), the High performance power plan on desktops
  and removing preinstalled apps such as News, Weather, Copilot, Clipchamp
  and Solitaire. **Custom** lets you tick everything yourself and also offers
  "no apps in the background", the DiagTrack telemetry service and a few more
  apps (Teams, new Outlook, Sticky Notes ...).
- Every row shows what will change on this PC (current → new). Things that
  are already on, or don't apply to this Windows build or to laptops, are
  greyed out.
- A System Restore point is made first (System Restore is turned on for C:
  if it's off). If that fails, nothing else runs.
- Apps are removed for you and for new user accounts. The Store, App
  Installer (winget), Windows Security, frameworks and the Xbox parts games
  need are protected and can never be removed (`data/debloat.toml`).
- **Undo all** puts every optimization back and reinstalls removed apps from
  the Microsoft Store with winget. Settings you carried over with After reset
  are kept. Removed apps are recorded in
  `%LOCALAPPDATA%\NewGamePlus\apps-removed.toml`.
- After reset now ends with Debloat & Optimize, with the preset picker on
  its card. The profile's `[optimize]` section (`preset`, `add`, `remove`,
  `keep_apps`) is used.
- Command line: `ngplus optimize [--preset light|recommended|custom]
  [--undo-all]` and `ngplus restore --preset ...`.
- Settings can now also switch the power plan and change a service's start
  mode, each with exact undo.

### Changed
- The restore point in After reset runs right before Debloat & Optimize, so
  if it fails only that part is skipped.

### Fixed
- When applying a setting failed, its undo record could be dropped even if
  it was recorded earlier.
- The Windows disk was not found on PCs with one disk (Ready to reset).

## [0.4.0] - 2026-11-29

### Added
- **Folders**: back up the profile's folders (Documents and Pictures by
  default) plus any you add with **Add folder**. Sizes are shown before the
  backup, exclude patterns are respected, OneDrive online-only files are
  skipped (they would be downloaded), and a second backup only copies what
  changed. Paths are saved as `%USERPROFILE%\...`, so they work for a new
  user name.
- Restoring folders never deletes anything. Files that are already there and
  different are left alone, or, with **keep both** (`--replace-existing`),
  the file on the PC is renamed to `name (before NewGame+).ext` first.
- **Settings**: dark mode, file extensions, hidden files, File Explorer opening
  This PC, the classic right-click menu, taskbar alignment, the Task view
  button and Start menu web suggestions (`data/tweaks.toml`). The backup notes
  which ones are on; After reset turns them on again, together with the
  profile's list.
- Every setting can be undone exactly: the old values (and registry keys that
  didn't exist) are recorded in `%LOCALAPPDATA%\NewGamePlus\tweaks-applied.toml`.
  `ngplus undo --all` (or `undo <ids>`) puts them back, with a preview first.
- Settings that need admin rights ask Windows once (UAC) for the whole batch.
- **Ready to reset** screen after a backup: finds Windows ISOs on your drives,
  mounts one read-only and starts Windows setup; or opens *Reset this PC*; or
  explains the USB route. It shows the drive Windows is on, so the right one
  is picked in setup, and warns about *Delete files from all drives*.
- After reset mentions `C:\Windows.old` when the old install is still there.

### Changed
- The gaming profile no longer lists a taskbar "End task" setting; there is no
  Microsoft documentation for it yet.

## [0.3.0] - 2026-11-29

### Added
- **Game saves** with [Ludusavi](https://github.com/mtkennerly/ludusavi):
  Before reset lists the games it found (with total size) and backs their
  saves up to `<backup>\saves`, with a `games.txt` list. After reset puts
  them back where each game expects them.
- Ludusavi is found next to `ngplus.exe`, in the backup's `tools\` folder, on
  PATH or in winget's folders. When it's missing, the preview says so and it
  is downloaded with winget when the job starts. A copy is kept in the backup,
  so restoring saves works before winget is ready.
- People who already use Ludusavi keep their own Ludusavi settings; everyone
  else gets a private one in `%LOCALAPPDATA%\NewGamePlus\ludusavi`.
- The restore preview warns when a game already has saves on this PC that
  would be replaced.

### Changed
- Category cards show as many app and game names as fit, instead of
  stretching the window.

## [0.2.0] - 2026-11-29

### Added
- **Before reset**: pick a backup drive (never the Windows drive), see what was
  found, preview, then back up. The backup goes to `<drive>\NewGamePlus`.
- **Apps backup** with winget: saves `winget export` output, an app list with
  names, and `manual.txt` with programs winget can't reinstall. Runtimes,
  drivers and other noise are left off that list (`data/apps.toml`).
- Common apps that winget fails to match (for example per-user installs of
  Discord or Steam) are saved with their known winget ID.
- **After reset**: finds `NewGamePlus` folders on all drives (or browse to
  one), choose which apps to reinstall, preview, then restore. Apps that are
  already installed are skipped; failures go on the "install by hand" list.
- The backup keeps a copy of `ngplus.exe`, so it can run straight from the drive.
- Progress screen with per-step status, a live log, time estimate and Cancel.
- Command line: `ngplus backup` and `ngplus restore` with `--preview`,
  `--only` and `--yes`.
- Profiles (`profiles/default.toml`, `profiles/gaming.toml`): extra apps to
  install, apps to skip, folders, tweaks and the optimize preset.
- Every job is logged to the backup's `logs\` folder and to
  `%LOCALAPPDATA%\NewGamePlus\logs`.
- Release workflow: tagged builds publish `ngplus.exe` with a SHA-256 checksum.

## [0.1.0] - 2026-11-29

Project skeleton (not released).

### Added
- Cargo workspace with `ngplus-core` (logic, no UI) and `ngplus` (Slint app).
- App window with a sidebar, the Home screen and placeholder screens for
  Before reset, After reset, Debloat & Optimize and PC Health.
- Logging to the console and to `%LOCALAPPDATA%\NewGamePlus\logs`.
- Windows manifest: runs as the normal user, per-monitor DPI aware, long paths.
- UI navigation tests using Slint's headless testing backend.
- CI on Windows: format check, clippy, tests and release build.

[Unreleased]: https://github.com/Rihardo3212/newgame-plus/compare/v0.13.3...HEAD
[0.13.3]: https://github.com/Rihardo3212/newgame-plus/compare/v0.13.2...v0.13.3
[0.13.2]: https://github.com/Rihardo3212/newgame-plus/compare/v0.13.1...v0.13.2
[0.13.1]: https://github.com/Rihardo3212/newgame-plus/compare/v0.13.0...v0.13.1
[0.13.0]: https://github.com/Rihardo3212/newgame-plus/compare/v0.12.1...v0.13.0
[0.12.1]: https://github.com/Rihardo3212/newgame-plus/compare/v0.12.0...v0.12.1
[0.12.0]: https://github.com/Rihardo3212/newgame-plus/compare/v0.11.2...v0.12.0
[0.11.2]: https://github.com/Rihardo3212/newgame-plus/compare/v0.11.1...v0.11.2
[0.11.1]: https://github.com/Rihardo3212/newgame-plus/compare/v0.11.0...v0.11.1
[0.11.0]: https://github.com/Rihardo3212/newgame-plus/compare/v0.10.0...v0.11.0
[0.10.0]: https://github.com/Rihardo3212/newgame-plus/compare/v0.9.0...v0.10.0
[0.9.0]: https://github.com/Rihardo3212/newgame-plus/compare/v0.8.1...v0.9.0
[0.8.1]: https://github.com/Rihardo3212/newgame-plus/compare/v0.8.0...v0.8.1
[0.8.0]: https://github.com/Rihardo3212/newgame-plus/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/Rihardo3212/newgame-plus/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/Rihardo3212/newgame-plus/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/Rihardo3212/newgame-plus/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/Rihardo3212/newgame-plus/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/Rihardo3212/newgame-plus/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/Rihardo3212/newgame-plus/releases/tag/v0.2.0
