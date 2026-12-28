# Codaris installer for Windows (x64 and ARM64).
# Downloads a verified GitHub Release ZIP, validates its SHA-256 checksum
# before extraction, and installs codaris.exe plus its bundled plugin locally.
#
# Usage:
#   irm https://raw.githubusercontent.com/brutalstein/codaris/main/scripts/install.ps1 | iex
#   .\scripts\install.ps1 [-Version v0.2.0] [-InstallDir "$env:LOCALAPPDATA\Programs\Codaris"] [-NoPathUpdate]
param(
    [string]$Version = 'latest',
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA 'Programs\Codaris'),
    [switch]$NoPathUpdate
)

$ErrorActionPreference = 'Stop'
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
$Repo = 'brutalstein/codaris'

$arch = switch ([System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture) {
    'X64'   { 'x64' }
    'Arm64' {
        Write-Warning 'Native Windows ARM64 archive is not published yet; installing Windows x64 binary (runs via Windows ARM64 emulation).'
        'x64'
    }
    default { throw "Unsupported Windows architecture: $_" }
}

function Invoke-FetchWithRetry {
    param([string]$Uri, [string]$OutFile, [int]$Attempts = 3)
    for ($i = 1; $i -le $Attempts; $i++) {
        try {
            Invoke-WebRequest -UseBasicParsing -Uri $Uri -OutFile $OutFile
            return
        } catch {
            if ($i -eq $Attempts) { throw }
            Start-Sleep -Seconds (2 * $i)
        }
    }
}

$archiveName = "codaris-windows-$arch.zip"
$checksumName = "codaris-windows-$arch.sha256"

if ($Version -eq 'latest') {
    $baseUrl = "https://github.com/$Repo/releases/latest/download"
} else {
    if (-not $Version.StartsWith('v')) { $Version = "v$Version" }
    $baseUrl = "https://github.com/$Repo/releases/download/$Version"
}

$tmp = Join-Path ([IO.Path]::GetTempPath()) ("codaris-install-" + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force -Path $tmp | Out-Null

try {
    $archivePath = Join-Path $tmp $archiveName
    $checksumPath = Join-Path $tmp $checksumName

    Write-Host "Downloading $archiveName ($Version)..."
    Invoke-FetchWithRetry -Uri "$baseUrl/$archiveName" -OutFile $archivePath
    Invoke-FetchWithRetry -Uri "$baseUrl/$checksumName" -OutFile $checksumPath

    $expected = ((Get-Content -LiteralPath $checksumPath -Raw).Trim() -split '\s+')[0].ToLowerInvariant()
    $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $archivePath).Hash.ToLowerInvariant()
    if ([string]::IsNullOrWhiteSpace($expected) -or $expected -ne $actual) {
        throw "SHA-256 verification FAILED! Expected $expected, got $actual"
    }
    Write-Host "SHA-256 verified: $actual"

    $extractDir = Join-Path $tmp 'extracted'
    Expand-Archive -LiteralPath $archivePath -DestinationPath $extractDir -Force

    $sourceRoot = Join-Path $extractDir 'codaris'
    if (-not (Test-Path -LiteralPath (Join-Path $sourceRoot 'codaris.exe'))) {
        throw 'Release archive layout invalid: codaris/codaris.exe not found.'
    }

    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    $destExe = Join-Path $InstallDir 'codaris.exe'
    $oldExe = Join-Path $InstallDir 'codaris.exe.old'
    if (Test-Path -LiteralPath $oldExe) {
        Remove-Item -Force -LiteralPath $oldExe -ErrorAction SilentlyContinue
    }
    # Atomic swap so upgrades succeed even if an active MCP server holds codaris.exe open.
    if (Test-Path -LiteralPath $destExe) {
        Move-Item -LiteralPath $destExe -Destination $oldExe -Force
    }
    Copy-Item -LiteralPath (Join-Path $sourceRoot 'codaris.exe') -Destination $destExe -Force
    Remove-Item -Force -LiteralPath $oldExe -ErrorAction SilentlyContinue
    if (Test-Path -LiteralPath (Join-Path $sourceRoot 'plugin')) {
        $pluginDest = Join-Path $InstallDir 'plugin'
        if (Test-Path -LiteralPath $pluginDest) { Remove-Item -Recurse -Force -LiteralPath $pluginDest }
        Copy-Item -Recurse -Force -LiteralPath (Join-Path $sourceRoot 'plugin') -Destination $pluginDest
    }

    if (-not $NoPathUpdate) {
        $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
        $parts = @()
        if (-not [string]::IsNullOrWhiteSpace($userPath)) {
            $parts = $userPath -split ';' | Where-Object { -not [string]::IsNullOrWhiteSpace($_) }
        }
        $alreadyPresent = $parts | Where-Object { $_.TrimEnd('\') -ieq $InstallDir.TrimEnd('\') }
        if (-not $alreadyPresent) {
            $newPath = ($parts + $InstallDir) -join ';'
            [Environment]::SetEnvironmentVariable('Path', $newPath, 'User')
            Write-Host "Added $InstallDir to user PATH. Open a new terminal to pick it up."
        }
    }

    $installedExe = Join-Path $InstallDir 'codaris.exe'
    $ver = & $installedExe --version
    Write-Host "`nInstalled $ver"
    Write-Host "  Binary: $installedExe"
    Write-Host "  Plugin: $(Join-Path $InstallDir 'plugin')"
    Write-Host "`nNext steps:"
    Write-Host "  codaris doctor"
    Write-Host "  claude plugin marketplace add $Repo"
    Write-Host "  claude plugin install codaris@codaris-marketplace"
} finally {
    Remove-Item -Recurse -Force -LiteralPath $tmp -ErrorAction SilentlyContinue
}
