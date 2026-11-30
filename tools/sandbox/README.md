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

### Game folders

Games on other drives are remembered together with the game saves. The
sandbox has no launchers, but fake ones are enough:

1. Before step 2, copy `tools\sandbox\Fake-Launchers.ps1` to the backup
   folder and run it in an admin PowerShell in the sandbox
   (`B:\Fake-Launchers.ps1`). It makes a Steam library and an Epic install
   on B:, so they survive the reset.
2. Back up with `ngplus backup --to B: --only saves`. The preview lists
   `B:\SteamLibrary` and *Example Epic Game*.
3. Close the sandbox, start it again and restore with `--only saves`. Epic's
   `.item` file and `LauncherInstalled.dat` entry are back in
   `C:\ProgramData\Epic`, and *Do these yourself* says to add
   `B:\SteamLibrary` in Steam.
4. `ngplus launchers --undo` removes only what NewGame+ added.

Game saves need Ludusavi from winget. If winget didn't install, use a
profile with `[saves] enabled = false`: only the game folders step runs.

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

### Debloat & Optimize

This changes Windows itself, so test it here or in a VM, never on your own
PC. Windows Sandbox has no Store and very few preinstalled apps, so app
removal is best tested on a fresh VM ([tools/vm](../vm/README.md)); the settings, power plan, restore
point and Undo all work in the sandbox too.

1. Open **Debloat & Optimize**. Each card shows what would change
   (current → new); things that are already on or don't apply are greyed out.
2. Pick **Recommended**, then **Preview**. The first step is the restore
   point; Windows asks for admin permission once for the steps with a shield.
3. Apply. Check that:
   - a restore point named "NewGame+ before optimizing" exists
     (`Get-ComputerRestorePoint` in an admin PowerShell; the sandbox may not
     support System Restore, in which case the job stops there and nothing
     else changes, which is the expected behaviour),
   - the power plan is High performance on a desktop (`powercfg /list`),
   - the policies are set (`reg query HKLM\Software\Policies\Microsoft\Windows\DataCollection`),
   - removed apps are gone for the user and for new users
     (`Get-AppxPackage`, `Get-AppxProvisionedPackage -Online`).
4. **Undo all**: optimizations go back, removed apps are reinstalled from the
   Store, and your own settings (dark mode and so on) stay.

The command line does the same:

```powershell
B:\NewGamePlus\ngplus.exe optimize --preset recommended --preview
B:\NewGamePlus\ngplus.exe optimize --preset recommended
B:\NewGamePlus\ngplus.exe optimize --undo-all
```

### PC Health

Fixes change startup entries, services and scheduled tasks, so test them
here.

1. Open **PC Health** and click **Take a snapshot**.
2. Add things that start with Windows, in an admin PowerShell:

   ```powershell
   New-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -Name ExampleRun -Value 'notepad.exe'
   sc.exe create ExampleSvc binPath= 'C:\Windows\System32\svchost.exe -k Example' start= auto
   schtasks /Create /TN ExampleTask /TR notepad.exe /SC DAILY /ST 12:00
   ```

3. Open PC Health again (it rescans each time). The three show up as new.
   Click **Disable**, **Set to Manual** and **Disable**; each shows a preview
   first, and the service asks for admin permission. Check:
   - `Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'` has no ExampleRun,
   - `sc.exe qc ExampleSvc` shows `DEMAND_START`,
   - `schtasks /Query /TN ExampleTask` shows `Disabled`.
   `ngplus health --fix-all` does all three from the command line.
4. **Undo all** in the History card puts all three back exactly
   (`AUTO_START`, `Ready`, and the Run value with its original text).
5. **Cleanup**: the sizes match what's in `%TEMP%` (files older than a day)
   and the shader cache folders. After cleaning, the folders still exist.
6. **Weekly check**: click **Turn on** (or `ngplus health --weekly on`).
   `schtasks /Query /TN "NewGame+ weekly health check" /V /FO LIST` shows a
   weekly task on Sundays, interactive only. Run it with
   `schtasks /Run /TN "NewGame+ weekly health check"`: with nothing new it
   only writes `%LOCALAPPDATA%\NewGamePlus\health-check.toml`; after adding
   a Run entry it opens NewGame+ on PC Health, and running it again with the
   same finding doesn't. **Turn off** removes the task.

### Settings: mouse and keyboard

A profile with `enable = ["mouse_acceleration_off", "sticky_keys_shortcut_off"]`
and `restore --only settings` changes `HKCU\Control Panel\Mouse`
(MouseSpeed, MouseThreshold1, MouseThreshold2 from 1/6/10 to 0/0/0) and
`HKCU\Control Panel\Accessibility\StickyKeys` Flags (510 to 506).
`ngplus undo --all` puts the old values back.

### Updater

The update replaces `ngplus.exe`, so copy it out of the read-only mapped
folder first:

```powershell
Copy-Item B:\NewGamePlus\ngplus.exe $env:USERPROFILE\Desktop\ngplus.exe
& $env:USERPROFILE\Desktop\ngplus.exe update --check
& $env:USERPROFILE\Desktop\ngplus.exe update --reinstall --yes
```

`--reinstall` downloads the newest release even when it isn't newer, so the
whole path (download, SHA-256 check, replace) can be tested with the current
version. Check that `(Get-FileHash ngplus.exe -Algorithm SHA256).Hash`
matches the release's `ngplus.exe.sha256` afterwards. With the network off
(`Disable-NetAdapter *` in the sandbox), the app must still start normally
and `update --check` must fail with a clear message.
