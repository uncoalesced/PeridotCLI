# Engineered by uncoalesced
# Peridot CLI installer for Windows (supports local repo build and remote curl/irm one-liner).

$ErrorActionPreference = "Stop"

$PrdtHome = if ($env:PERIDOT_HOME -and $env:PERIDOT_HOME.Trim() -ne "") {
    $env:PERIDOT_HOME.Trim()
} else {
    Join-Path $env:USERPROFILE ".prdt"
}

foreach ($sub in @("bin", "skills", "plugins", "memory", "sessions", "tmp")) {
    $dir = Join-Path $PrdtHome $sub
    if (-not (Test-Path $dir)) {
        New-Item -ItemType Directory -Path $dir -Force | Out-Null
    }
}

$ScriptPath = $MyInvocation.MyCommand.Path
$RepoRoot = if ($ScriptPath) { Split-Path -Parent (Split-Path -Parent $ScriptPath) } else { "" }
$IsLocalRepo = ($RepoRoot -ne "") -and (Test-Path (Join-Path $RepoRoot "Cargo.toml"))

$InstallDir = if ($env:PERIDOT_BIN_DIR -and $env:PERIDOT_BIN_DIR.Trim() -ne "") {
    $env:PERIDOT_BIN_DIR.Trim()
} else {
    Join-Path $PrdtHome "bin"
}
if (-not (Test-Path $InstallDir)) {
    New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null
}

function Copy-BundledSkills([string]$SourceSkillsDir, [string]$DestSkillsDir) {
    if (-not (Test-Path $SourceSkillsDir)) { return }
    Get-ChildItem -Path $SourceSkillsDir -Directory | ForEach-Object {
        $skillMd = Join-Path $_.FullName "SKILL.md"
        if (Test-Path $skillMd) {
            $target = Join-Path $DestSkillsDir $_.Name
            if (-not (Test-Path $target)) {
                New-Item -ItemType Directory -Path $target -Force | Out-Null
            }
            Copy-Item $skillMd (Join-Path $target "SKILL.md") -Force
        }
    }
}

if ($IsLocalRepo) {
    Push-Location $RepoRoot
    try {
        Write-Host "[peridot] Building release binaries..." -ForegroundColor Green
        cargo build --release
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build --release failed with exit code $LASTEXITCODE"
        }
        $ReleaseDir = Join-Path $RepoRoot "target\release"
        Copy-Item (Join-Path $ReleaseDir "peridot.exe") (Join-Path $InstallDir "peridot.exe") -Force
        Copy-Item (Join-Path $ReleaseDir "peridot.exe") (Join-Path $InstallDir "prdt.exe") -Force
        Copy-Item (Join-Path $ReleaseDir "pmem-mcp.exe") (Join-Path $InstallDir "pmem-mcp.exe") -Force
        Copy-BundledSkills (Join-Path $RepoRoot "skills") (Join-Path $PrdtHome "skills")
    }
    finally {
        Pop-Location
    }
} else {
    $ZipUrl = "https://github.com/uncoalesced/PeridotCLI/releases/latest/download/peridot-windows-x86_64.zip"
    $TmpDir = Join-Path $PrdtHome "tmp"
    $ZipPath = Join-Path $TmpDir "PeridotCLI.zip"
    $Downloaded = $false
    try {
        Write-Host "[peridot] Downloading release archive from GitHub..." -ForegroundColor Green
        Invoke-WebRequest -Uri $ZipUrl -OutFile $ZipPath -UseBasicParsing
        Expand-Archive -Path $ZipPath -DestinationPath $InstallDir -Force
        if (Test-Path (Join-Path $InstallDir "peridot.exe")) {
            Copy-Item (Join-Path $InstallDir "peridot.exe") (Join-Path $InstallDir "prdt.exe") -Force
            $Downloaded = $true
        }
    } catch {
        Write-Host "[peridot] No release archive found; building from source..." -ForegroundColor Yellow
    } finally {
        Remove-Item $ZipPath -Force -ErrorAction SilentlyContinue
    }

    if ($Downloaded) {
        Copy-BundledSkills (Join-Path $InstallDir "skills") (Join-Path $PrdtHome "skills")
    } else {
        $CloneDir = Join-Path $TmpDir "PeridotCLI-src"
        if (Test-Path $CloneDir) { Remove-Item $CloneDir -Recurse -Force }
        git clone --depth 1 "https://github.com/uncoalesced/PeridotCLI.git" $CloneDir
        if ($LASTEXITCODE -ne 0) { throw "git clone failed" }
        Push-Location $CloneDir
        try {
            cargo build --release
            if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed" }
            $ReleaseDir = Join-Path $CloneDir "target\release"
            Copy-Item (Join-Path $ReleaseDir "peridot.exe") (Join-Path $InstallDir "peridot.exe") -Force
            Copy-Item (Join-Path $ReleaseDir "peridot.exe") (Join-Path $InstallDir "prdt.exe") -Force
            Copy-Item (Join-Path $ReleaseDir "pmem-mcp.exe") (Join-Path $InstallDir "pmem-mcp.exe") -Force
            Copy-BundledSkills (Join-Path $CloneDir "skills") (Join-Path $PrdtHome "skills")
        }
        finally {
            Pop-Location
            Remove-Item $CloneDir -Recurse -Force -ErrorAction SilentlyContinue
        }
    }
}

$NormInstallDir = $InstallDir.TrimEnd('\')
$UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
$Segments = @()
if ($UserPath) {
    $Segments = $UserPath.Split(';', [System.StringSplitOptions]::RemoveEmptyEntries)
}
$AlreadyOnUserPath = $Segments | Where-Object { $_.TrimEnd('\').ToLowerInvariant() -eq $NormInstallDir.ToLowerInvariant() }
if (-not $AlreadyOnUserPath) {
    $BasePath = if ($UserPath) { $UserPath.TrimEnd(';') } else { "" }
    $NewUserPath = if ($BasePath) { "$BasePath;$NormInstallDir" } else { $NormInstallDir }
    [Environment]::SetEnvironmentVariable("Path", $NewUserPath, "User")
    Write-Host "[peridot] Added $NormInstallDir to User PATH." -ForegroundColor Green
} else {
    Write-Host "[peridot] $NormInstallDir already on User PATH." -ForegroundColor DarkGray
}

if ($env:Path -notlike "*$NormInstallDir*") {
    $env:Path = "$($env:Path.TrimEnd(';'));$NormInstallDir"
}

Write-Host "[peridot] Home layout ready at $PrdtHome" -ForegroundColor Green
Write-Host "[peridot] Installed: peridot.exe, prdt.exe, pmem-mcp.exe -> $InstallDir" -ForegroundColor Green
Write-Host "[peridot] Zero telemetry. Run 'peridot setup' to configure your provider, API keys, and skills." -ForegroundColor Cyan
