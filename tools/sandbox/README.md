# Testing in Windows Sandbox

NewGame+ changes Windows settings, removes apps and reinstalls software.
Test those parts in a throwaway Windows, never on your main PC.
[Windows Sandbox](https://learn.microsoft.com/windows/security/application-security/application-isolation/windows-sandbox/)
is the easiest option: it is built into Windows 11 Pro, and everything in it
is deleted when you close it.

## One-time setup

1. Open **Turn Windows features on or off**, tick **Windows Sandbox**, restart.
2. Build the app: `cargo build --release -p ngplus`

## Run

```powershell
.\tools\sandbox\Start-NGplusSandbox.ps1
```

The sandbox starts, makes a drive **B:** for backups, installs winget
(a few minutes; see `C:\NGplus\setup.log`) and opens NewGame+.

Options: `-NoWinget` skips the winget install, `-Clean` empties the backup
folder first, `-Exe <path>` tests another build (for example a downloaded release).

## Test a full reset

1. In the sandbox, install an app or two (`winget install 7zip.7zip`).
2. **Before reset** → pick **B:** → preview → back up.
3. Close the sandbox. This is the "reset": the sandbox Windows is gone, the
   backup on B: is not (it lives in `%TEMP%\NewGamePlus-sandbox\backup` on your PC).
4. Start the sandbox again with the same script.
5. **After reset** → pick the backup on B: → preview → restore.

### Game saves

The sandbox has no games, so Ludusavi finds nothing there. To test saves,
make a fake one before step 2:

1. Create `C:\FakeGame\save\slot1.sav` with any text in it.
2. Open Ludusavi (`%LOCALAPPDATA%\Microsoft\WinGet\Links\ludusavi.exe` after the
   first backup, or download it), go to **Custom games**, add a game with the
   file path `C:/FakeGame/save/*`, and close it.
3. Back up, close the sandbox, start it again, and restore: `slot1.sav` comes back.

On a VM with a real game installed, nothing extra is needed.

The command line works too:

```powershell
B:\NewGamePlus\ngplus.exe restore --from B:\NewGamePlus --preview
```

### Folders and settings

1. Before step 2, put a few files in `Documents`, and change some settings:
   dark mode, show file extensions, taskbar on the left.
2. Back up. The **Settings** card lists what it found.
3. After the "reset", restore. Folders come back; files that are already
   there are left alone unless **keep both** is ticked.
4. The settings are turned on again. Some need a sign-out to show.
5. Undo them and check that everything is back to the Windows defaults:

```powershell
B:\NewGamePlus\ngplus.exe undo --all --preview
B:\NewGamePlus\ngplus.exe undo --all
```

### Ready to reset

After a backup, **Continue** opens *Ready to reset*. Copy a Windows 11 ISO
into `%TEMP%\NewGamePlus-sandbox\backup` first and it is found on B:.
**Mount & start setup** mounts it and starts Windows setup; close setup
before it gets to installing. The sandbox can't reinstall itself.
