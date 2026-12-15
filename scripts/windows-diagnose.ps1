<#
.SYNOPSIS
  Folio diagnostics for a Windows laptop: the machine's spec, whether it is
  ready for Folio, and (when Folio is installed) what Folio stores and how it
  runs here.

.DESCRIPTION
  Read-only: changes nothing, installs nothing, uses no network. Needs only the
  Windows PowerShell 5.1 that ships with Windows 10 and 11.

  Run it as a normal user, the way Folio runs. Running it again from an
  administrator PowerShell shows which readings need admin rights (BitLocker's
  manage-bde does).

  It records no transcript text, recording names, user name or computer name:
  Folio's library is reported as file counts and sizes, the user profile path
  is written as %USERPROFILE%, and a folder outside it (a redirected one, whose
  path names the server and the user) only by its drive or as a network share.
  Device names (microphones, GPU) are kept as Windows reports them.

  Output goes to folio-diagnostics-<time>\ beside this script: report.json, and
  with -Watch, watch.csv and watch-summary.json.

.PARAMETER Watch
  Also sample Folio once a second for this many seconds: CPU, memory, the
  computer's free memory, and any network connection Folio's processes open.
  Start Folio first, start this, then transcribe or record. Ctrl+C stops early;
  watch.csv keeps every sample taken.

.PARAMETER OutDir
  Where to write the results. Defaults to the folder this script is in.

.EXAMPLE
  powershell -NoProfile -ExecutionPolicy Bypass -File .\windows-diagnose.ps1

.EXAMPLE
  powershell -NoProfile -ExecutionPolicy Bypass -File .\windows-diagnose.ps1 -Watch 900
#>
[CmdletBinding()]
param(
    [ValidateRange(0, 86400)][int]$Watch = 0,
    [string]$OutDir
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$script:Notes = New-Object System.Collections.Generic.List[string]
$script:Findings = New-Object System.Collections.Generic.List[object]

# Run a reading; on failure note why and return nothing, so one missing reading
# never stops the rest.
function Get-Safe {
    param([string]$What, [scriptblock]$Block)
    try { & $Block } catch { $script:Notes.Add("${What}: $($_.Exception.Message)") }
}

function Get-RegValue {
    param([string]$Path, [string]$Name)
    try { (Get-ItemProperty -LiteralPath $Path -Name $Name -ErrorAction Stop).$Name } catch { $null }
}

function Add-Finding {
    param([ValidateSet('OK', 'WARN', 'FAIL', 'INFO')][string]$Level, [string]$Text)
    $script:Findings.Add([pscustomobject]@{ level = $Level; text = $Text })
}

function ConvertTo-GB { param([double]$Bytes) [math]::Round($Bytes / 1GB, 1) }

function Get-FolderSize {
    param([string]$Path)
    if (-not (Test-Path -LiteralPath $Path)) { return $null }
    $files = @(Get-ChildItem -LiteralPath $Path -Recurse -File -Force -ErrorAction SilentlyContinue)
    [ordered]@{ files = $files.Count; gb = ConvertTo-GB (($files | Measure-Object Length -Sum).Sum) }
}

# Where a folder is, without naming anyone: in the user profile, written from
# %USERPROFILE%; elsewhere (a redirected folder, whose path names the server
# and the user), only by its drive or as a network share.
function Get-Place {
    param([string]$Path)
    if (-not $Path) { return $null }
    $home_ = $env:USERPROFILE.TrimEnd('\')
    if ($Path -eq $home_ -or $Path.StartsWith("$home_\", [StringComparison]::OrdinalIgnoreCase)) {
        return '%USERPROFILE%' + $Path.Substring($home_.Length)
    }
    if ($Path.StartsWith('\\')) { return 'a network share' }
    if ($Path -match '^[A-Za-z]:') { return "$($Path.Substring(0, 2).ToUpper()), outside the user profile" }
    'outside the user profile'
}

# Folio's main process (installed as Folio.exe, or kindtech-transcribe-app.exe
# from a dev build) and every process under it (WebView2).
function Get-FolioProcessIds {
    param([string]$InstallDir)
    $all = @(Get-CimInstance Win32_Process -Property ProcessId, ParentProcessId, Name, ExecutablePath)
    $ids = New-Object 'System.Collections.Generic.HashSet[int]'
    foreach ($p in $all) {
        $byName = $p.Name -match '^(Folio|kindtech-transcribe-app)\.exe$'
        $byPath = $InstallDir -and $p.ExecutablePath -and $p.ExecutablePath.StartsWith($InstallDir, [StringComparison]::OrdinalIgnoreCase)
        if ($byName -or $byPath) { [void]$ids.Add([int]$p.ProcessId) }
    }
    if ($ids.Count -eq 0) { return }
    do {
        $added = 0
        foreach ($p in $all) {
            if (-not $ids.Contains([int]$p.ProcessId) -and $ids.Contains([int]$p.ParentProcessId)) {
                [void]$ids.Add([int]$p.ProcessId)
                $added++
            }
        }
    } while ($added -gt 0)
    $ids
}

$loopback = @('127.0.0.1', '::1', '0.0.0.0', '::')

function Get-RemoteConnections {
    param([int[]]$Ids)
    if (-not $Ids) { return }
    # Fails rather than finding nothing, so a reading that couldn't be made
    # never passes for one with no connections.
    Get-NetTCPConnection -ErrorAction Stop |
        Where-Object { $Ids -contains [int]$_.OwningProcess -and $_.State -ne 'Listen' -and $loopback -notcontains $_.RemoteAddress } |
        ForEach-Object { "$($_.RemoteAddress):$($_.RemotePort) ($($_.State))" }
}

$started = Get-Date
$stamp = $started.ToString('yyyyMMdd-HHmmss')
if (-not $OutDir) { $OutDir = $PSScriptRoot }
if (-not $OutDir) { $OutDir = (Get-Location).Path }
$OutDir = Join-Path $OutDir "folio-diagnostics-$stamp"
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

Write-Host 'Reading this computer (about 30 seconds)...'

# --- Who is running this ---------------------------------------------------
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$elevated = (New-Object Security.Principal.WindowsPrincipal($identity)).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
$inAdminGroup = [bool]((whoami /groups) -match 'S-1-5-32-544')

# --- Machine ----------------------------------------------------------------
$cs = Get-Safe 'Win32_ComputerSystem' { Get-CimInstance Win32_ComputerSystem }
$os = Get-Safe 'Win32_OperatingSystem' { Get-CimInstance Win32_OperatingSystem }
$cpu = Get-Safe 'Win32_Processor' { Get-CimInstance Win32_Processor | Select-Object -First 1 }
$sticks = @(Get-Safe 'Win32_PhysicalMemory' { Get-CimInstance Win32_PhysicalMemory })
$slots = Get-Safe 'Win32_PhysicalMemoryArray' { (Get-CimInstance Win32_PhysicalMemoryArray | Measure-Object MemoryDevices -Sum).Sum }
$gpus = @(Get-Safe 'Win32_VideoController' { Get-CimInstance Win32_VideoController })
$npu = Get-Safe 'NPU' { Get-PnpDevice -Class ComputeAccelerator -PresentOnly -ErrorAction SilentlyContinue | Select-Object -ExpandProperty FriendlyName -First 1 }
$archNames = @{ 0 = 'x86'; 5 = 'ARM'; 9 = 'x64'; 12 = 'ARM64' }
$arch = if ($cpu) { $archNames[[int]$cpu.Architecture] } else { $env:PROCESSOR_ARCHITECTURE }

# The same total Folio reads (GetPhysicallyInstalled is higher; this is what Windows can use).
$ramGB = if ($cs) { ConvertTo-GB $cs.TotalPhysicalMemory } else { $null }
$memory = [ordered]@{
    usable_gb = $ramGB
    sticks    = @($sticks | ForEach-Object {
            $speed = if ($_.ConfiguredClockSpeed) { $_.ConfiguredClockSpeed } else { $_.Speed }
            [ordered]@{ gb = ConvertTo-GB $_.Capacity; mhz = $speed; slot = $_.DeviceLocator }
        })
    slots     = $slots
}

$power = Get-Safe 'PowerStatus' {
    Add-Type -AssemblyName System.Windows.Forms
    $p = [System.Windows.Forms.SystemInformation]::PowerStatus
    [ordered]@{
        on_mains        = ("$($p.PowerLineStatus)" -eq 'Online')
        has_battery     = ("$($p.BatteryChargeStatus)" -notmatch 'NoSystemBattery')
        battery_percent = [int]($p.BatteryLifePercent * 100)
    }
}
$modeNames = @{
    '00000000-0000-0000-0000-000000000000' = 'Balanced'
    'ded574b5-45a0-4f42-8737-46345c09c238' = 'Best performance'
    '961cc777-2547-4f9d-8174-7d86181b8a7a' = 'Best power efficiency'
}
$modeGuid = Get-RegValue 'HKLM:\SYSTEM\CurrentControlSet\Control\Power\User\PowerSchemes' 'ActiveOverlayAcPowerScheme'
$powerMode = if ($modeGuid -and $modeNames.ContainsKey($modeGuid)) { $modeNames[$modeGuid] } else { $modeGuid }
$powerPlan = Get-Safe 'powercfg' { ((powercfg /getactivescheme) -join ' ').Trim() }

# --- Disk -------------------------------------------------------------------
# Folio keeps model packs, recordings and transcripts under %LOCALAPPDATA%
# (earlier versions used %APPDATA%; Folio moves them at its next launch).
$dataDrive = if ($env:LOCALAPPDATA -match '^[A-Za-z]:') { $env:LOCALAPPDATA.Substring(0, 2).ToUpper() } else { $null }
$diskFor = if ($dataDrive) { $dataDrive } else { $env:SystemDrive }
$logical = Get-Safe 'Win32_LogicalDisk' { Get-CimInstance Win32_LogicalDisk -Filter "DeviceID='$diskFor'" }
$physical = Get-Safe 'PhysicalDisk' {
    $n = (Get-Partition -DriveLetter $diskFor.Substring(0, 1) | Get-Disk).Number
    Get-PhysicalDisk | Where-Object { "$($_.DeviceId)" -eq "$n" } | Select-Object -First 1
}
# Get-PhysicalDisk may give these as names or as numbers.
$mediaNames = @{ '0' = 'Unspecified'; '3' = 'HDD'; '4' = 'SSD'; '5' = 'SCM' }
$busNames = @{ '7' = 'USB'; '8' = 'RAID'; '10' = 'SAS'; '11' = 'SATA'; '12' = 'SD'; '13' = 'MMC'; '17' = 'NVMe' }
$media = if ($physical) { "$($physical.MediaType)" } else { $null }
if ($media -and $mediaNames.ContainsKey($media)) { $media = $mediaNames[$media] }
$bus = if ($physical) { "$($physical.BusType)" } else { $null }
if ($bus -and $busNames.ContainsKey($bus)) { $bus = $busNames[$bus] }
$disk = [ordered]@{
    drive    = $diskFor
    free_gb  = if ($logical) { ConvertTo-GB $logical.FreeSpace } else { $null }
    size_gb  = if ($logical) { ConvertTo-GB $logical.Size } else { $null }
    media    = $media
    bus      = $bus
    model    = if ($physical) { $physical.FriendlyName } else { (Get-Safe 'Win32_DiskDrive' { Get-CimInstance Win32_DiskDrive | Select-Object -First 1 -ExpandProperty Model }) }
}

# --- Windows ----------------------------------------------------------------
$cvKey = 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion'
$dpi = Get-RegValue 'HKCU:\Control Panel\Desktop\WindowMetrics' 'AppliedDPI'
$scale = if ($dpi) { [math]::Round($dpi / 96 * 100) } else { 100 }
$screen = $gpus | Where-Object { $_.CurrentHorizontalResolution } | Select-Object -First 1
$windows = [ordered]@{
    edition       = if ($os) { $os.Caption } else { $null }
    version       = Get-RegValue $cvKey 'DisplayVersion'
    build         = "$(Get-RegValue $cvKey 'CurrentBuild').$(Get-RegValue $cvKey 'UBR')"
    architecture  = $arch
    s_mode        = ((Get-RegValue 'HKLM:\SYSTEM\CurrentControlSet\Control\CI\Policy' 'SkuPolicyRequired') -eq 1)
    ui_language   = (Get-UICulture).Name
    region        = (Get-Culture).Name
    screen        = if ($screen) { "$($screen.CurrentHorizontalResolution) x $($screen.CurrentVerticalResolution)" } else { $null }
    scale_percent = $scale
    # The size apps lay out in. Folio's window opens at 1000 x 720.
    logical_screen = if ($screen) { "$([math]::Round($screen.CurrentHorizontalResolution * 100 / $scale)) x $([math]::Round($screen.CurrentVerticalResolution * 100 / $scale))" } else { $null }
    domain_joined = if ($cs) { [bool]$cs.PartOfDomain } else { $null }
    entra_joined  = [bool]((Get-Safe 'dsregcmd' { dsregcmd /status }) -match 'AzureAdJoined\s*:\s*YES')
    intune        = [bool](Get-Safe 'Enrollments' { Get-ChildItem 'HKLM:\SOFTWARE\Microsoft\Enrollments' -ErrorAction Stop | Get-ItemProperty | Where-Object { $_.ProviderID -eq 'MS DM Server' } })
}

# --- What Folio needs ---------------------------------------------------------
$wv2Guid = '{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
$webview2 = $null
foreach ($root in 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients', 'HKLM:\SOFTWARE\Microsoft\EdgeUpdate\Clients', 'HKCU:\Software\Microsoft\EdgeUpdate\Clients') {
    $v = Get-RegValue "$root\$wv2Guid" 'pv'
    if ($v -and $v -ne '0.0.0.0') { $webview2 = $v; break }
}
$defender = Get-Safe 'Defender' { Get-MpComputerStatus | Select-Object AMServiceEnabled, RealTimeProtectionEnabled }
$smartScreen = [ordered]@{
    policy_enabled = Get-RegValue 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\System' 'EnableSmartScreen'
    policy_level   = Get-RegValue 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\System' 'ShellSmartScreenLevel'
}

# --- Microphone ---------------------------------------------------------------
$micKey = 'Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone'
$endpoints = @(Get-Safe 'AudioEndpoint' { Get-PnpDevice -Class AudioEndpoint -PresentOnly -ErrorAction SilentlyContinue })
# Capture endpoints have ids under {0.0.1.00000000}; playback under {0.0.0.00000000}.
$inputs = @($endpoints | Where-Object { $_.InstanceId -match '\{0\.0\.1\.' } | ForEach-Object { [ordered]@{ name = $_.FriendlyName; status = "$($_.Status)" } })
$folioMicUse = Get-Safe 'microphone use' {
    $k = Get-ChildItem "HKCU:\$micKey\NonPackaged" -ErrorAction Stop | Where-Object { $_.PSChildName -match 'folio|kindtech' } | Select-Object -First 1
    if ($k) {
        $stop = (Get-ItemProperty -LiteralPath $k.PSPath).LastUsedTimeStop
        if ($stop) { [DateTime]::FromFileTime([int64]$stop).ToString('yyyy-MM-dd HH:mm') } else { 'in use now' }
    }
}
$microphone = [ordered]@{
    access_device   = Get-RegValue "HKLM:\$micKey" 'Value'
    access_user     = Get-RegValue "HKCU:\$micKey" 'Value'
    access_desktop_apps = Get-RegValue "HKCU:\$micKey\NonPackaged" 'Value'
    policy          = Get-RegValue 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\AppPrivacy' 'LetAppsAccessMicrophone'
    inputs          = $inputs
    folio_last_used = $folioMicUse
}

# --- Encryption and where data lives ------------------------------------------
$blNames = @{ 1 = 'on'; 2 = 'off'; 3 = 'encrypting'; 4 = 'decrypting'; 5 = 'suspended'; 6 = 'on (locked)'; 7 = 'not encryptable'; 8 = 'waiting for activation' }
$blRaw = Get-Safe 'BitLocker (Shell)' { (New-Object -ComObject Shell.Application).NameSpace($diskFor).Self.ExtendedProperty('System.Volume.BitLockerProtection') }
$blState = if ($null -ne $blRaw -and $blNames.ContainsKey([int]$blRaw)) { $blNames[[int]$blRaw] } else { 'not reported' }
# manage-bde, as this user, for comparison: Folio doesn't run it, and reads
# the Shell property above, which needs no admin rights.
$manageBde = Get-Safe 'manage-bde' {
    $ErrorActionPreference = 'Continue'
    $out = (& manage-bde -status $diskFor 2>&1 | Out-String)
    [ordered]@{
        exit_code       = $LASTEXITCODE
        protection_line = (($out -split "`r?`n") | Where-Object { $_ -match 'Protection Status' } | Select-Object -First 1)
        denied          = [bool]($out -match 'denied|administrat')
    }
}
if ($manageBde -and $manageBde.protection_line) { $manageBde.protection_line = $manageBde.protection_line.Trim() }

$sid = $identity.User.Value
$userProfile = Get-Safe 'Win32_UserProfile' { Get-CimInstance Win32_UserProfile -Filter "SID='$sid'" }
$docs = [Environment]::GetFolderPath('MyDocuments')
$storage = [ordered]@{
    bitlocker           = $blState
    bitlocker_raw       = $blRaw
    manage_bde          = $manageBde
    appdata             = Get-Place $env:APPDATA
    appdata_on_network  = $env:APPDATA.StartsWith('\\')
    roaming_profile     = if ($userProfile) { [bool]$userProfile.RoamingConfigured } else { $null }
    documents           = Get-Place $docs
    documents_on_onedrive = [bool]($docs -match 'OneDrive')
}

# --- Folio --------------------------------------------------------------------
$uninstall = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*',
'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*',
'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*'
$entry = Get-Safe 'Folio install' { Get-ItemProperty $uninstall -ErrorAction SilentlyContinue | Where-Object { $_.DisplayName -like 'Folio*' } | Select-Object -First 1 }
$installDir = $null
if ($entry) {
    $installDir = $entry.InstallLocation
    if (-not $installDir -and $entry.UninstallString) { $installDir = Split-Path ($entry.UninstallString.Trim('"')) }
    if ($installDir) { $installDir = $installDir.Trim('"').TrimEnd('\') }
}
$exe = if ($installDir) { Get-ChildItem -LiteralPath $installDir -Filter *.exe -ErrorAction SilentlyContinue | Where-Object { $_.Name -notmatch '^unins' } | Select-Object -First 1 }
# Folio's data folder: AppData\Roaming in earlier versions; AppData\Local from the move on.
$roamingData = Join-Path $env:APPDATA 'uk.kindtech.folio'
$localData = Join-Path $env:LOCALAPPDATA 'uk.kindtech.folio'
$dataDir = if (Test-Path -LiteralPath $localData) { $localData } else { $roamingData }
$libraryDir = Join-Path $dataDir 'library'
$libraryFiles = @(Get-ChildItem -LiteralPath $libraryDir -Recurse -File -Force -ErrorAction SilentlyContinue)
$runs = @(Get-Safe 'import-speed.json' {
        $path = Join-Path $dataDir 'import-speed.json'
        if (Test-Path -LiteralPath $path) { (Get-Content -Raw -LiteralPath $path | ConvertFrom-Json) | ForEach-Object { $_ } }
    })
# Minutes per hour of audio, as Folio counts it: imports of a minute or more without speaker labels.
$perHour = @($runs | Where-Object { -not $_.diarize -and $_.audio_s -ge 60 -and $_.elapsed_s -gt 0 } | ForEach-Object { $_.elapsed_s / $_.audio_s * 60 } | Sort-Object)
$median = $null
if ($perHour.Count) {
    $mid = [int][math]::Floor($perHour.Count / 2)
    $median = if ($perHour.Count % 2) { $perHour[$mid] } else { ($perHour[$mid - 1] + $perHour[$mid]) / 2 }
    $median = [math]::Round($median, 1)
}

$folioIds = @(Get-Safe 'Folio processes' { Get-FolioProcessIds $installDir })
$folioProcs = @(if ($folioIds.Count) { Get-Process -Id $folioIds -ErrorAction SilentlyContinue })
# $null when they couldn't be read.
$folioConnections = $null
try { $folioConnections = @(Get-RemoteConnections $folioIds) }
catch { $script:Notes.Add("Folio connections: $($_.Exception.Message)") }
$folio = [ordered]@{
    installed      = [bool]$entry
    version        = if ($entry) { $entry.DisplayVersion } else { $null }
    install_dir    = $installDir
    exe            = if ($exe) { $exe.Name } else { $null }
    exe_signature  = if ($exe) { Get-Safe 'signature' { "$((Get-AuthenticodeSignature -LiteralPath $exe.FullName).Status)" } } else { $null }
    data_dir       = if (Test-Path -LiteralPath $dataDir) { Get-Place $dataDir } else { $null }
    data_in_both   = ((Test-Path -LiteralPath $roamingData) -and (Test-Path -LiteralPath $localData))
    packs          = @(Get-ChildItem -LiteralPath (Join-Path $dataDir 'packs') -Directory -ErrorAction SilentlyContinue | ForEach-Object { [ordered]@{ name = $_.Name; gb = (Get-FolderSize $_.FullName).gb } })
    unpacked_models = Get-FolderSize (Join-Path $dataDir 'verified-models')
    library        = @($libraryFiles | Group-Object { $_.Extension.ToLower() } | ForEach-Object {
            [ordered]@{ ext = $_.Name; files = $_.Count; mb = [math]::Round((($_.Group | Measure-Object Length -Sum).Sum) / 1MB, 1) }
        })
    vocabulary_lines = @(Get-Content -LiteralPath (Join-Path $dataDir 'vocabulary.txt') -ErrorAction SilentlyContinue).Count
    timed_imports  = $runs.Count
    minutes_per_hour_each = @($perHour | ForEach-Object { [math]::Round($_, 1) })
    median_minutes_per_hour = $median
    running        = ($folioProcs.Count -gt 0)
    processes      = @($folioProcs | ForEach-Object {
            [ordered]@{ name = $_.ProcessName; working_set_mb = [math]::Round($_.WorkingSet64 / 1MB); peak_working_set_mb = [math]::Round($_.PeakWorkingSet64 / 1MB); private_mb = [math]::Round($_.PrivateMemorySize64 / 1MB) }
        })
    remote_connections = $folioConnections
}

# --- Findings -----------------------------------------------------------------
if ($windows.s_mode) { Add-Finding FAIL 'Windows is in S mode: it only runs Store apps, so the Folio installer will not run.' }
if ($arch -eq 'ARM64') { Add-Finding WARN 'ARM64 processor: Folio is built for x64 and would run under emulation, more slowly.' }
if ($ramGB) {
    if ($ramGB -lt 7) { Add-Finding WARN "$ramGB GB usable memory: below the 8 GB floor Folio is sized for." }
    elseif ($ramGB -lt 11) { Add-Finding INFO "$ramGB GB usable memory: Folio should place this machine in Essentials (under 11 GB)." }
    elseif ($npu -and $ramGB -ge 14) { Add-Finding INFO "$ramGB GB usable memory and an NPU ($npu): Standard, or Copilot+ if the NPU is 40+ TOPS." }
    else { Add-Finding INFO "$ramGB GB usable memory: Folio should place this machine in Standard." }
}
if ($sticks.Count -eq 1) { Add-Finding WARN 'One memory module: probably single-channel, which slows transcription.' }
if ($cpu -and $cpu.NumberOfCores -lt 4) { Add-Finding WARN "$($cpu.NumberOfCores) CPU cores: below the 4-core floor." }
if ($null -ne $disk.free_gb -and $disk.free_gb -lt 3) { Add-Finding WARN "$($disk.free_gb) GB free on ${diskFor}: a model pack and a few hours of recordings need about 3 GB." }
if ($disk.media -eq 'HDD') { Add-Finding WARN 'Spinning hard disk: model loading and saving will be slow.' }
if ($webview2) { Add-Finding OK "WebView2 runtime $webview2." }
else { Add-Finding FAIL 'No WebView2 runtime: Folio cannot show its window. The installer tries to download it, which needs internet.' }
if ($smartScreen.policy_level -eq 'Block') { Add-Finding FAIL 'SmartScreen policy is Block: Windows will not offer "Run anyway" for the unsigned installer.' }
if ($defender -and -not $defender.RealTimeProtectionEnabled) { Add-Finding INFO 'Defender real-time protection is off: timings here may be faster than on a typical machine.' }
if ($power) {
    if ($power.has_battery -and -not $power.on_mains) { Add-Finding WARN "On battery ($($power.battery_percent)%): plug in before timing anything." }
}
if ($powerMode -and $powerMode -ne 'Best performance') { Add-Finding INFO "Power mode: $powerMode. The bench runbook times on Best performance." }
foreach ($scope in 'access_device', 'access_user', 'access_desktop_apps') {
    if ($microphone[$scope] -eq 'Deny') { Add-Finding FAIL "Microphone access is off ($scope): recording in Folio will fail. Settings > Privacy & security > Microphone." }
}
if ($microphone.policy -eq 2) { Add-Finding FAIL 'A policy blocks microphone access: recording in Folio will fail.' }
if ($inputs.Count -eq 0) { Add-Finding WARN 'No microphone found.' }
else { Add-Finding OK "Microphones: $(($inputs | ForEach-Object { $_.name }) -join '; ')." }
# As Folio reads the same value: on (or locked) is encrypted; any other state is not.
switch -Regex ($blState) {
    '^on' { Add-Finding OK "BitLocker is on for ${diskFor}: Folio should NOT show its encryption warning." }
    '^not reported' { Add-Finding INFO "BitLocker state for $diskFor was not reported." }
    default { Add-Finding WARN "BitLocker is $blState for ${diskFor}: Folio SHOULD show its encryption warning." }
}
if ($manageBde -and $manageBde.denied) { Add-Finding INFO "manage-bde needs admin rights here. Folio doesn't use it: the BitLocker line above is what Folio sees." }
if (($storage.appdata_on_network -or $storage.roaming_profile) -and $dataDir -eq $roamingData) { Add-Finding FAIL 'Roaming profile or redirected AppData: Folio keeps recordings and transcripts in AppData\Roaming, which leaves this device.' }
if ($folio.data_in_both) { Add-Finding WARN 'Folio data exists in both AppData\Roaming and AppData\Local.' }
if ($storage.documents_on_onedrive) { Add-Finding INFO 'Documents is synced to OneDrive: exports saved there leave this device.' }
if ($windows.domain_joined -or $windows.entra_joined -or $windows.intune) { Add-Finding INFO "Managed device (domain: $($windows.domain_joined), Entra: $($windows.entra_joined), Intune: $($windows.intune))." }
if ($screen -and ($screen.CurrentVerticalResolution * 100 / $scale) -lt 800) { Add-Finding WARN "Logical screen $($windows.logical_screen) at $scale% scaling: Folio's 1000 x 720 window may not fit above the taskbar." }
if (-not $folio.installed) { Add-Finding INFO 'Folio is not installed.' }
else { Add-Finding INFO "Folio $($folio.version) installed; exe signature: $($folio.exe_signature)." }
if ($median) { Add-Finding INFO "Folio has timed $($perHour.Count) import(s) here: median $median minutes per hour of audio." }
if ($folio.remote_connections.Count) { Add-Finding FAIL "Folio has network connections open: $($folio.remote_connections -join ', ')." }
elseif ($folio.running -and $null -ne $folio.remote_connections) { Add-Finding OK 'Folio is running with no network connections.' }
elseif ($folio.running) { Add-Finding INFO "Folio is running, but its network connections couldn't be read (see notes)." }
if ($elevated) { Add-Finding INFO 'Ran as administrator. Folio runs as a normal user: run this again from a normal PowerShell to see what Folio sees.' }

# --- Write the report ---------------------------------------------------------
$report = [ordered]@{
    tool       = 'folio windows-diagnose.ps1'
    taken      = $started.ToString('s')
    elevated   = $elevated
    admin_user = $inAdminGroup
    machine    = [ordered]@{
        maker     = if ($cs) { $cs.Manufacturer } else { $null }
        model     = if ($cs) { $cs.Model } else { $null }
        cpu       = if ($cpu) { $cpu.Name.Trim() } else { $null }
        cores     = if ($cpu) { $cpu.NumberOfCores } else { $null }
        threads   = if ($cpu) { $cpu.NumberOfLogicalProcessors } else { $null }
        max_mhz   = if ($cpu) { $cpu.MaxClockSpeed } else { $null }
        memory    = $memory
        disk      = $disk
        gpus      = @($gpus | ForEach-Object { [ordered]@{ name = $_.Name; driver = $_.DriverVersion } })
        npu       = $npu
        power     = $power
        power_mode = $powerMode
        power_plan = $powerPlan
    }
    windows    = $windows
    prerequisites = [ordered]@{ webview2 = $webview2; defender = $defender; smartscreen = $smartScreen }
    microphone = $microphone
    storage    = $storage
    folio      = $folio
    findings   = $script:Findings
    notes      = $script:Notes
}

function Hide-User {
    param([string]$Text)
    $home_ = $env:USERPROFILE
    $Text.Replace($home_.Replace('\', '\\'), '%USERPROFILE%').Replace($home_, '%USERPROFILE%')
}

$json = Hide-User ($report | ConvertTo-Json -Depth 8)
[IO.File]::WriteAllText((Join-Path $OutDir 'report.json'), $json, (New-Object Text.UTF8Encoding($false)))

# --- Print the summary ----------------------------------------------------------
$m = $report.machine
$stickText = if ($sticks.Count) { "$($sticks.Count) module(s): $(($memory.sticks | ForEach-Object { "$($_.gb) GB @ $($_.mhz) MHz" }) -join ', ')" } else { 'modules not reported' }
Write-Host ''
Write-Host "Folio diagnostics, $($started.ToString('yyyy-MM-dd HH:mm'))"
Write-Host "  Machine   $($m.maker) $($m.model)"
Write-Host "  CPU       $($m.cpu), $($m.cores) cores / $($m.threads) threads ($arch)"
Write-Host "  Memory    $ramGB GB usable; $stickText; $slots slot(s)"
Write-Host "  Disk      $diskFor $($disk.free_gb) GB free of $($disk.size_gb) GB; $($disk.media) $($disk.bus) $($disk.model)"
Write-Host "  GPU/NPU   $(($gpus | ForEach-Object { $_.Name }) -join '; ') / $(if ($npu) { $npu } else { 'no NPU listed' })"
Write-Host "  Windows   $($windows.edition) $($windows.version) build $($windows.build); $($windows.ui_language); screen $($windows.screen) at $scale%"
Write-Host "  Power     $(if ($power) { if ($power.on_mains) { 'on mains' } else { "on battery $($power.battery_percent)%" } }); mode $powerMode"
Write-Host ''
foreach ($f in $script:Findings) { Write-Host ("  [{0,-4}] {1}" -f $f.level, (Hide-User $f.text)) }
if ($script:Notes.Count) { Write-Host ''; Write-Host "  $($script:Notes.Count) reading(s) unavailable; see notes in report.json." }
Write-Host ''
Write-Host "Saved: $(Hide-User (Join-Path $OutDir 'report.json'))"

# --- Watch Folio while it works ---------------------------------------------------
if ($Watch -gt 0) {
    $csv = Join-Path $OutDir 'watch.csv'
    $threads = [Environment]::ProcessorCount
    $seen = @{}
    $peak = [ordered]@{ working_set_mb = 0; private_mb = 0; main_peak_working_set_mb = 0; cpu_percent = 0; min_free_gb = $null; samples = 0; connection_readings = 0 }
    $ids = @()
    $prevCpu = $null
    $prevTime = $null
    $deadline = (Get-Date).AddSeconds($Watch)
    $tick = 0
    Write-Host ''
    Write-Host "Watching Folio for $Watch s, once a second. Transcribe or record now. Ctrl+C stops early."
    try {
        while ((Get-Date) -lt $deadline) {
            if ($tick % 5 -eq 0) { $ids = @(Get-FolioProcessIds $installDir) }
            $tick++
            $now = Get-Date
            $procs = @(if ($ids.Count) { Get-Process -Id $ids -ErrorAction SilentlyContinue })
            $cpuS = 0.0; $ws = 0; $priv = 0; $mainPeak = 0
            foreach ($p in $procs) {
                if ($p.TotalProcessorTime) { $cpuS += $p.TotalProcessorTime.TotalSeconds }
                $ws += $p.WorkingSet64
                $priv += $p.PrivateMemorySize64
                if ($p.ProcessName -match '^(Folio|kindtech-transcribe-app)$') { $mainPeak = [math]::Max($mainPeak, $p.PeakWorkingSet64) }
            }
            $cpuPct = 0
            if ($null -ne $prevCpu) {
                $wall = ($now - $prevTime).TotalSeconds
                if ($wall -gt 0) { $cpuPct = [math]::Round([math]::Min(100, [math]::Max(0, ($cpuS - $prevCpu) / ($wall * $threads) * 100))) }
            }
            $prevCpu = $cpuS; $prevTime = $now
            $freeGB = Get-Safe 'free memory' { [math]::Round((Get-CimInstance Win32_OperatingSystem -Property FreePhysicalMemory).FreePhysicalMemory / 1MB, 2) }
            # Only a reading taken while Folio runs says anything about its connections.
            $remote = @()
            if ($procs.Count) {
                try {
                    $remote = @(Get-RemoteConnections $ids)
                    $peak.connection_readings++
                }
                catch {
                    # Not counted as a reading.
                }
            }
            foreach ($r in $remote) { $seen[$r] = $true }

            [pscustomobject][ordered]@{
                time = $now.ToString('HH:mm:ss'); processes = $procs.Count; cpu_percent = $cpuPct
                working_set_mb = [math]::Round($ws / 1MB); private_mb = [math]::Round($priv / 1MB)
                free_gb = $freeGB; connections = ($remote -join ' ')
            } | Export-Csv -LiteralPath $csv -Append -NoTypeInformation

            $peak.samples++
            $peak.working_set_mb = [math]::Max($peak.working_set_mb, [math]::Round($ws / 1MB))
            $peak.private_mb = [math]::Max($peak.private_mb, [math]::Round($priv / 1MB))
            $peak.main_peak_working_set_mb = [math]::Max($peak.main_peak_working_set_mb, [math]::Round($mainPeak / 1MB))
            $peak.cpu_percent = [math]::Max($peak.cpu_percent, $cpuPct)
            if ($null -ne $freeGB -and ($null -eq $peak.min_free_gb -or $freeGB -lt $peak.min_free_gb)) { $peak.min_free_gb = $freeGB }
            Write-Host ("`r  {0}  cpu {1,3}%  Folio {2,5} MB  free {3,5} GB  connections {4}   " -f $now.ToString('HH:mm:ss'), $cpuPct, [math]::Round($ws / 1MB), $freeGB, $seen.Count) -NoNewline

            $rest = 1000 - ((Get-Date) - $now).TotalMilliseconds
            if ($rest -gt 0) { Start-Sleep -Milliseconds ([int]$rest) }
        }
    }
    finally {
        $peak['connections_seen'] = @($seen.Keys)
        $summary = $peak | ConvertTo-Json -Depth 4
        [IO.File]::WriteAllText((Join-Path $OutDir 'watch-summary.json'), $summary, (New-Object Text.UTF8Encoding($false)))
        Write-Host ''
        Write-Host ''
        Write-Host "  Peak Folio memory   $($peak.working_set_mb) MB working set, $($peak.private_mb) MB private (main process peak $($peak.main_peak_working_set_mb) MB)"
        Write-Host "  Peak Folio CPU      $($peak.cpu_percent)% of all $threads threads"
        Write-Host "  Least free memory   $($peak.min_free_gb) GB"
        if ($seen.Count) { Write-Host "  [FAIL] Network connections: $(@($seen.Keys) -join ', ')" }
        elseif ($peak.connection_readings) { Write-Host "  [OK  ] No network connections from Folio in $($peak.connection_readings) reading(s)." }
        else { Write-Host "  [INFO] Folio's connections were never read: it wasn't running, or Windows didn't list connections." }
        Write-Host "Saved: $(Hide-User $csv)"
    }
}
