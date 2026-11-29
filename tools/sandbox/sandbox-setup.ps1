# Runs inside Windows Sandbox when it starts (see Start-NGplusSandbox.ps1).
# Makes drive B: for the backup, installs winget, and opens NewGame+.
param([switch]$NoWinget)

$log = 'C:\NGplus\setup.log'
Start-Transcript -Path $log -Append | Out-Null

# The backup "drive". It points to a folder on the real PC, so it survives
# closing the sandbox, just like a USB stick survives a reset.
subst B: C:\NGplus\backup

if (-not $NoWinget) {
    # Windows Sandbox has no winget. This is Microsoft's documented way to add it.
    Write-Host 'Installing winget (takes a few minutes)...'
    try {
        $ProgressPreference = 'SilentlyContinue'
        Install-PackageProvider -Name NuGet -Force | Out-Null
        Install-Module -Name Microsoft.WinGet.Client -Force -Repository PSGallery | Out-Null
        Repair-WinGetPackageManager -AllUsers
        Write-Host 'winget is ready.'
    } catch {
        Write-Warning "Could not install winget: $_"
    }
}

Copy-Item C:\NGplus\app\ngplus.exe "$env:USERPROFILE\Desktop\ngplus.exe" -Force
Stop-Transcript | Out-Null
Start-Process "$env:USERPROFILE\Desktop\ngplus.exe"
