# Changelog

All notable changes to NewGame+ are listed here.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and the project uses [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added
- Cargo workspace with `ngplus-core` (logic, no UI) and `ngplus` (Slint app).
- App window with a sidebar, the Home screen and placeholder screens for
  Before reset, After reset, Debloat & Optimize and PC Health.
- Logging to the console and to `%LOCALAPPDATA%\NewGamePlus\logs`.
- Windows manifest: runs as the normal user, per-monitor DPI aware, long paths.
- UI navigation tests using Slint's headless testing backend.
- CI on Windows: format check, clippy, tests and release build.
