# CopyTej Context Menu Registry Setup
# Run this script as Administrator to register CopyTej in the Windows Right-Click Context Menu.

$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $isAdmin) {
    Write-Warning "This script must be run as Administrator to modify system registry."
    Write-Host "Relaunching with administrative privileges..."
    Start-Process powershell -ArgumentList "-NoProfile -ExecutionPolicy Bypass -File `"$PSCommandPath`"" -Verb RunAs
    exit
}

$registryPaths = @(
    "Registry::HKEY_CLASSES_ROOT\*\shell",
    "Registry::HKEY_CLASSES_ROOT\Directory\shell"
)

# Support Unregistration before executable lookup or registration
if ($args -contains "-Unregister" -or $args -contains "/u") {
    Write-Host "Unregistering CopyTej..."
    foreach ($rootPath in $registryPaths) {
        $copyKey = Join-Path $rootPath "CopyTejCopy"
        if (Test-Path $copyKey) { Remove-Item -Path $copyKey -Recurse -Force }

        $moveKey = Join-Path $rootPath "CopyTejMove"
        if (Test-Path $moveKey) { Remove-Item -Path $moveKey -Recurse -Force }
    }
    Write-Host "Successfully unregistered context menu bindings!"
    Read-Host "Press Enter to exit..."
    exit
}

# Determine executable path (workspace target first, then legacy src-tauri/target)
$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Definition
$candidates = @(
    (Join-Path $scriptDir "target\release\copytej-app.exe"),
    (Join-Path $scriptDir "target\debug\copytej-app.exe"),
    (Join-Path $scriptDir "src-tauri\target\release\copytej-app.exe"),
    (Join-Path $scriptDir "src-tauri\target\debug\copytej-app.exe")
)
$exePath = ""
foreach ($candidate in $candidates) {
    if (Test-Path $candidate) {
        $exePath = Resolve-Path $candidate
        break
    }
}

if ([string]::IsNullOrEmpty($exePath)) {
    Write-Error "Could not find copytej-app.exe in target release or debug folders. Please compile the application first (cargo build --release -p copytej-app)."
    Read-Host "Press Enter to exit..."
    exit
}

Write-Host "Found CopyTej executable at: $exePath"
Write-Host "Registering context menu entries..."

foreach ($rootPath in $registryPaths) {
    # Copy with CopyTej
    $copyKey = Join-Path $rootPath "CopyTejCopy"
    if (-not (Test-Path $copyKey)) { New-Item -Path $copyKey -Force | Out-Null }
    Set-ItemProperty -Path $copyKey -Name "(Default)" -Value "Copy with CopyTej" -Force
    Set-ItemProperty -Path $copyKey -Name "Icon" -Value "$exePath,0" -Force

    $copyCmd = Join-Path $copyKey "command"
    if (-not (Test-Path $copyCmd)) { New-Item -Path $copyCmd -Force | Out-Null }
    Set-ItemProperty -Path $copyCmd -Name "(Default)" -Value "`"$exePath`" `"%1`"" -Force

    # Move with CopyTej
    $moveKey = Join-Path $rootPath "CopyTejMove"
    if (-not (Test-Path $moveKey)) { New-Item -Path $moveKey -Force | Out-Null }
    Set-ItemProperty -Path $moveKey -Name "(Default)" -Value "Move with CopyTej" -Force
    Set-ItemProperty -Path $moveKey -Name "Icon" -Value "$exePath,0" -Force

    $moveCmd = Join-Path $moveKey "command"
    if (-not (Test-Path $moveCmd)) { New-Item -Path $moveCmd -Force | Out-Null }
    Set-ItemProperty -Path $moveCmd -Name "(Default)" -Value "`"$exePath`" -m `"%1`"" -Force
}

Write-Host "Successfully registered context menu bindings!"
Write-Host "You can now right-click any file or directory and copy/move it via CopyTej."
Write-Host "To unregister, run this script with '-Unregister' argument."

Read-Host "Press Enter to exit..."
