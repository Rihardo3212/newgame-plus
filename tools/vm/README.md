# Testing in a Hyper-V virtual machine

Windows Sandbox ([tools/sandbox](../sandbox/README.md)) covers almost
everything, but it has no Microsoft Store apps, so **removing preinstalled
apps** in Debloat & Optimize can only be tested on a normal Windows install.
A Hyper-V VM is the easiest way.

## One-time setup

1. Hyper-V needs Windows 11 Pro, Enterprise or Education. Turn it on in an
   admin PowerShell and restart:

   ```powershell
   Enable-WindowsOptionalFeature -Online -FeatureName Microsoft-Hyper-V -All
   ```

2. Download a Windows 11 ISO from
   [Microsoft](https://www.microsoft.com/software-download/windows11)
   ("Download Windows 11 Disk Image (ISO)").
3. Create the VM (admin PowerShell, in this repo):

   ```powershell
   .\tools\vm\New-NGplusVM.ps1 -Iso "$HOME\Downloads\Win11_English_x64.iso"
   ```

   It makes a Generation 2 VM with Secure Boot and a virtual TPM, 4 GB of
   memory and a disk that grows up to 64 GB (about 20 GB after install).
4. Start it in Hyper-V Manager, install Windows, and make a checkpoint named
   **fresh** once the desktop shows. Revert to it before each test.

## Test app removal

1. Get `ngplus.exe` into the VM (Releases page, or paste it in an Enhanced
   session).
2. Check which apps are there: `Get-AppxPackage | Select Name` and
   `Get-AppxProvisionedPackage -Online | Select DisplayName`.
3. Open **Debloat & Optimize**, pick **Recommended**, **Preview**, then
   apply. The removable apps that are installed (News, Weather, Solitaire,
   Clipchamp ...) are listed. Windows asks for admin permission up to
   three times: for the restore point, for removing the apps for new
   users, and for the settings.
4. Check that they are gone for this user and for new users (run both
   commands from step 2 again), and that the Store, App Installer and
   Windows Security are still there.
5. **Undo all**: the removed apps come back from the Store with winget.
   This needs the network and can take a few minutes (the first app took
   about 8 minutes on a fresh install). Right after setup, winget can be
   missing for a while; the undo preview then says so.
6. Revert to the **fresh** checkpoint.

The command line does the same:

```powershell
.\ngplus.exe optimize --preset recommended --preview
.\ngplus.exe optimize --preset recommended
.\ngplus.exe optimize --undo-all
```

## Test Prepare USB

Hyper-V can't pass a USB stick to a VM, but Windows setup also reads
`Autounattend.xml` from a CD/DVD, so the answer file can be tested with a
second DVD drive:

1. Build the ISO (no admin needed). It holds the same files **Prepare USB**
   writes to a stick:

   ```powershell
   .\tools\vm\New-AnswerIso.ps1
   ```

2. Make a new VM (or one without Windows yet) with `New-NGplusVM.ps1`, then
   in an admin PowerShell add the ISO as a second DVD drive:

   ```powershell
   Add-VMDvdDrive -VMName NewGamePlus-Test -Path "$env:TEMP\NewGamePlus-answer.iso"
   ```

3. Install Windows. Check that:
   - setup still asks for the language, edition and **the disk** (nothing is
     wiped by itself), and after the restarts for the region and keyboard,
   - there is no license page, no Microsoft account sign-in, no account
     page and no privacy ("Express settings") page; setup signs in to the
     local account from the ISO (`tester` by default, `-Account` changes it)
     without a password,
   - `NewGame+.exe` is on the desktop and NewGame+ opens on **After reset**
     right after the first sign-in,
   - it opens only once (not again after a restart).

   If none of this happens, look in `C:\Windows\Panther\setupact.log` for
   `UnattendSearch`. Setup only keeps an answer file it finds on the stick
   when the file has a `windowsPE` pass; without one it logs "does not meet
   criteria" and the later passes never run. If the license page shows,
   check that the answer ISO is really in: Shift+F10 in setup, then
   `diskpart` and `list volume` should show `NGPLUS`. After rebuilding the
   ISO, Hyper-V can list its path while the drive says "No Media"; set the
   drive's path again.
