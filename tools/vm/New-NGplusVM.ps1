<#
.SYNOPSIS
    Creates a Hyper-V virtual machine for testing NewGame+ on a normal
    Windows 11 install.

.DESCRIPTION
    Windows Sandbox has no Store apps, so app removal (Debloat & Optimize)
    can only be tested on a real install. This script makes a Windows 11
    ready VM (Generation 2, Secure Boot, virtual TPM) that boots from a
    Windows 11 ISO you downloaded from Microsoft.

    It never changes anything on this PC besides the new VM and its disk.
    Run it from an admin PowerShell. Hyper-V must be turned on.

.PARAMETER Iso
    Path to a Windows 11 ISO (https://www.microsoft.com/software-download/windows11).

.PARAMETER Name
    VM name. Default: NewGamePlus-Test.

.PARAMETER Folder
    Where the VM's disk goes. Default: Hyper-V's own default folder.

.PARAMETER DiskGB
    Maximum disk size. The disk grows as needed; a fresh install uses about 20 GB.

.PARAMETER MemoryGB
    Startup memory. Default 4.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Iso,
    [string]$Name = 'NewGamePlus-Test',
    [string]$Folder,
    [int]$DiskGB = 64,
    [int]$MemoryGB = 4
)

$ErrorActionPreference = 'Stop'

$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).
    IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $admin) { throw 'Run this from an admin PowerShell (right-click > Run as administrator).' }

if (-not (Get-Command New-VM -ErrorAction SilentlyContinue)) {
    throw @'
Hyper-V is not turned on. Turn it on (needs a restart), then run this again:
  Enable-WindowsOptionalFeature -Online -FeatureName Microsoft-Hyper-V -All
'@
}

$Iso = (Resolve-Path $Iso).Path
if ([IO.Path]::GetExtension($Iso) -ne '.iso') { throw "$Iso is not an .iso file." }
if (Get-VM -Name $Name -ErrorAction SilentlyContinue) {
    throw "A VM named '$Name' already exists. Pick another -Name or remove it in Hyper-V Manager."
}

if (-not $Folder) { $Folder = (Get-VMHost).VirtualHardDiskPath }
$vhd = Join-Path $Folder "$Name.vhdx"
if (Test-Path $vhd) { throw "$vhd already exists; not overwriting it." }

$free = (Get-PSDrive ([IO.Path]::GetPathRoot($vhd).Substring(0, 1))).Free / 1GB
if ($free -lt 30) { Write-Warning ("Only {0:N0} GB free where the disk goes; a Windows install needs about 25 GB." -f $free) }

$switch = Get-VMSwitch -Name 'Default Switch' -ErrorAction SilentlyContinue
if (-not $switch) { $switch = Get-VMSwitch | Where-Object SwitchType -eq 'External' | Select-Object -First 1 }

Write-Host "Creating $Name ..."
$vmArgs = @{
    Name               = $Name
    Generation         = 2
    MemoryStartupBytes = $MemoryGB * 1GB
    NewVHDPath         = $vhd
    NewVHDSizeBytes    = $DiskGB * 1GB
}
if ($switch) { $vmArgs.SwitchName = $switch.Name }
$vm = New-VM @vmArgs
Set-VMProcessor $vm -Count ([Math]::Min(4, [Environment]::ProcessorCount))
Set-VMMemory $vm -DynamicMemoryEnabled $true -MinimumBytes 2GB -MaximumBytes ($MemoryGB * 1GB)
Set-VMFirmware $vm -EnableSecureBoot On -SecureBootTemplate 'MicrosoftWindows'
Set-VMKeyProtector $vm -NewLocalKeyProtector
Enable-VMTPM $vm
Set-VM $vm -AutomaticCheckpointsEnabled $false -EnhancedSessionTransportType HvSocket

$dvd = Add-VMDvdDrive $vm -Path $Iso -Passthru
Set-VMFirmware $vm -FirstBootDevice $dvd

Write-Host @"

Done. Next:
  1. Open Hyper-V Manager, double-click '$Name', click Start and press a key
     to boot from the ISO. Install Windows 11 as usual.
  2. When the desktop shows, make a checkpoint (Action > Checkpoint) named
     'fresh'. Reverting to it gives a clean Windows again in seconds.
  3. Get NewGame+ into the VM: download it from the Releases page inside the
     VM, or copy and paste ngplus.exe in an Enhanced session.
  4. Follow tools\vm\README.md.

To delete the VM later: Remove-VM '$Name'; then delete $vhd
"@
if (-not $switch) { Write-Warning 'No network switch found; the VM has no network. Add one in Hyper-V Manager > Virtual Switch Manager.' }
