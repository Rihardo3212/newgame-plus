# Fake Steam and Epic installs with games on B:, for testing Game folders in
# Windows Sandbox. Run it in an admin PowerShell inside the sandbox.
$ErrorActionPreference = 'Stop'
$games = 'C:\NGplus\backup'   # shows as B:\ for the user
New-Item -ItemType Directory -Force "$games\Games\Example", "$games\SteamLibrary\steamapps\common\Zeta" | Out-Null
'game' | Set-Content "$games\Games\Example\Example.exe"
"`"AppState`"`n{`n`t`"appid`"`t`t`"1`"`n`t`"name`"`t`t`"Zeta Test Game`"`n}" | Set-Content "$games\SteamLibrary\steamapps\appmanifest_1.acf"

$steam = 'C:\Program Files (x86)\Steam\steamapps'
New-Item -ItemType Directory -Force $steam | Out-Null
"`"libraryfolders`"`n{`n`t`"0`"`n`t{`n`t`t`"path`"`t`t`"C:\\Program Files (x86)\\Steam`"`n`t}`n`t`"1`"`n`t{`n`t`t`"path`"`t`t`"B:\\SteamLibrary`"`n`t}`n}" | Set-Content "$steam\libraryfolders.vdf"

$epic = 'C:\ProgramData\Epic'
New-Item -ItemType Directory -Force "$epic\EpicGamesLauncher\Data\Manifests", "$epic\UnrealEngineLauncher" | Out-Null
@{ DisplayName = 'Example Epic Game'; AppName = 'ExampleApp'; InstallLocation = 'B:\Games\Example'; bIsIncompleteInstall = $false } | ConvertTo-Json | Set-Content "$epic\EpicGamesLauncher\Data\Manifests\ABC123.item"
@{ InstallationList = @(@{ InstallLocation = 'B:\Games\Example'; NamespaceId = 'ns'; ItemId = 'item'; ArtifactId = 'ExampleApp'; AppVersion = '1.0'; AppName = 'ExampleApp' }) } | ConvertTo-Json -Depth 4 | Set-Content "$epic\UnrealEngineLauncher\LauncherInstalled.dat"
'fake launchers ready'
