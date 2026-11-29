# Changelog

All notable changes to NewGame+ are listed here.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and the project uses [Semantic Versioning](https://semver.org/).
Versions below 1.0 are pre-releases for testing.

## [Unreleased]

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

[Unreleased]: https://github.com/Rihardo3212/newgame-plus/compare/v0.3.0...HEAD
[0.3.0]: https://github.com/Rihardo3212/newgame-plus/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/Rihardo3212/newgame-plus/releases/tag/v0.2.0
