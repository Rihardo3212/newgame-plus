<#
.SYNOPSIS
    Builds a small ISO with NewGame+'s Autounattend.xml and ngplus.exe, to
    test "Prepare USB" in a Hyper-V VM.

.DESCRIPTION
    Hyper-V can't pass a USB stick to a VM, but Windows setup also reads
    Autounattend.xml from the root of a CD/DVD. Attach this ISO as a second
    DVD drive next to the Windows ISO and install as usual.

    The ISO has the same files "Prepare USB" writes to a stick. Uses the
    IMAPI2 COM API that comes with Windows; no admin needed.

.PARAMETER Exe
    ngplus.exe to include. Default: target\release\ngplus.exe.

.PARAMETER Account
    Name of the local account setup makes (no password). Default: tester.

.PARAMETER Out
    ISO to write. Default: NewGamePlus-answer.iso in %TEMP%.
#>
[CmdletBinding()]
param(
    [string]$Exe,
    [string]$Account = 'tester',
    [string]$Out = (Join-Path $env:TEMP 'NewGamePlus-answer.iso')
)

$ErrorActionPreference = 'Stop'
$repo = Resolve-Path (Join-Path $PSScriptRoot '..\..')
if (-not $Exe) { $Exe = Join-Path $repo 'target\release\ngplus.exe' }
if (-not (Test-Path $Exe)) { throw "No exe at $Exe. Build it first: cargo build --release -p ngplus" }
if (Test-Path $Out) { throw "$Out already exists; delete it or pick another -Out." }

$stage = Join-Path $env:TEMP ("NewGamePlus-answer-" + [guid]::NewGuid().ToString('N').Substring(0, 8))
New-Item -ItemType Directory -Force (Join-Path $stage 'NewGamePlus-setup') | Out-Null
# Same as Prepare USB: the template with the account name filled in.
$xml = (Get-Content -Raw (Join-Path $repo 'data\autounattend.xml')).Replace('{{ACCOUNT}}', [Security.SecurityElement]::Escape($Account))
[IO.File]::WriteAllText((Join-Path $stage 'Autounattend.xml'), $xml, (New-Object Text.UTF8Encoding $false))
Copy-Item $Exe (Join-Path $stage 'NewGamePlus-setup\ngplus.exe')

$fs = New-Object -ComObject IMAPI2FS.MsftFileSystemImage
$fs.FileSystemsToCreate = 3   # ISO 9660 + Joliet
$fs.VolumeName = 'NGPLUS'
$fs.Root.AddTree($stage, $false)
$stream = $fs.CreateResultImage().ImageStream

# IStream -> file, without extra modules.
Add-Type -TypeDefinition @'
using System;
using System.IO;
using System.Runtime.InteropServices.ComTypes;
public static class IsoWriter {
    public static void Save(object comStream, string path) {
        var s = (IStream)comStream;
        var buf = new byte[1 << 20];
        var read = System.Runtime.InteropServices.Marshal.AllocHGlobal(sizeof(int));
        try {
            using (var f = File.Create(path)) {
                while (true) {
                    s.Read(buf, buf.Length, read);
                    int n = System.Runtime.InteropServices.Marshal.ReadInt32(read);
                    if (n == 0) break;
                    f.Write(buf, 0, n);
                }
            }
        } finally { System.Runtime.InteropServices.Marshal.FreeHGlobal(read); }
    }
}
'@
[IsoWriter]::Save($stream, $Out)
# IMAPI keeps the staged files open until its objects are released.
[void][Runtime.InteropServices.Marshal]::ReleaseComObject($stream)
[void][Runtime.InteropServices.Marshal]::ReleaseComObject($fs)
[GC]::Collect(); [GC]::WaitForPendingFinalizers()
Remove-Item $stage -Recurse -Force -ErrorAction SilentlyContinue
if (Test-Path $stage) { Write-Warning "Could not remove the temporary folder $stage; delete it later." }

Write-Host @"
Wrote $Out

In an admin PowerShell, add it to the test VM as a second DVD drive:
  Add-VMDvdDrive -VMName NewGamePlus-Test -Path '$Out'
Then revert to a VM with no Windows yet (or make a new one) and install.
"@
