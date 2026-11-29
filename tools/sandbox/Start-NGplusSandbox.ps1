<#
.SYNOPSIS
    Opens Windows Sandbox with NewGame+ ready to test.

.DESCRIPTION
    Windows Sandbox is a throwaway copy of Windows: everything in it is gone
    when you close it. That makes it a safe place to try NewGame+.

    The script maps two folders into the sandbox:
      C:\NGplus\app     ngplus.exe and the profiles (read-only)
      C:\NGplus\backup  shown as drive B: inside the sandbox; it lives on your
                        PC, so it survives closing the sandbox

    To test a full "reset":
      1. Run this script. In the sandbox, back up to B:.
      2. Close the sandbox (that is the reset).
      3. Run this script again. In the sandbox, restore from B:.

    Needs Windows 11 Pro/Enterprise/Education with the "Windows Sandbox"
    feature turned on (Turn Windows features on or off).

.PARAMETER Exe
    The ngplus.exe to test. Default: target\release\ngplus.exe in this repo.

.PARAMETER NoWinget
    Don't install winget in the sandbox (it isn't there by default). Without
    it the Apps step shows "winget is missing".

.PARAMETER Clean
    Empty the backup folder first.
#>
[CmdletBinding()]
param(
    [string]$Exe,
    [switch]$NoWinget,
    [switch]$Clean
)

$ErrorActionPreference = 'Stop'
$repo = Resolve-Path (Join-Path $PSScriptRoot '..\..')
if (-not $Exe) { $Exe = Join-Path $repo 'target\release\ngplus.exe' }
if (-not (Test-Path $Exe)) {
    throw "No exe at $Exe. Build it first: cargo build --release -p ngplus"
}
if (-not (Get-Command WindowsSandbox.exe -ErrorAction SilentlyContinue)) {
    throw 'Windows Sandbox is not turned on. Enable it in "Turn Windows features on or off" and restart.'
}

$root = Join-Path $env:TEMP 'NewGamePlus-sandbox'
$app = Join-Path $root 'app'
$backup = Join-Path $root 'backup'
New-Item -ItemType Directory -Force $app, $backup | Out-Null
if ($Clean) {
    Get-ChildItem $backup -Force | Remove-Item -Recurse -Force
    Write-Host "Emptied $backup"
}

Copy-Item $Exe (Join-Path $app 'ngplus.exe') -Force
Copy-Item (Join-Path $repo 'profiles') $app -Recurse -Force
Copy-Item (Join-Path $PSScriptRoot 'sandbox-setup.ps1') $app -Force

$installWinget = if ($NoWinget) { '-NoWinget' } else { '' }
$wsb = @"
<Configuration>
  <MemoryInMB>4096</MemoryInMB>
  <Networking>Enable</Networking>
  <MappedFolders>
    <MappedFolder>
      <HostFolder>$app</HostFolder>
      <SandboxFolder>C:\NGplus\app</SandboxFolder>
      <ReadOnly>true</ReadOnly>
    </MappedFolder>
    <MappedFolder>
      <HostFolder>$backup</HostFolder>
      <SandboxFolder>C:\NGplus\backup</SandboxFolder>
      <ReadOnly>false</ReadOnly>
    </MappedFolder>
  </MappedFolders>
  <LogonCommand>
    <Command>powershell.exe -NoProfile -ExecutionPolicy Bypass -File C:\NGplus\app\sandbox-setup.ps1 $installWinget</Command>
  </LogonCommand>
</Configuration>
"@
$wsbPath = Join-Path $root 'ngplus-test.wsb'
$wsb | Out-File -Encoding utf8 $wsbPath
Write-Host "Backup folder on this PC: $backup"
Write-Host 'Starting Windows Sandbox...'
Start-Process $wsbPath
