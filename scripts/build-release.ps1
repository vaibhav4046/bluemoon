$ErrorActionPreference = 'Stop'

$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $repoRoot
try {
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
        $cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
        if (Test-Path $cargoBin) {
            $env:Path = "$cargoBin;$env:Path"
        }
    }
    if (-not (Get-Command wix -ErrorAction SilentlyContinue)) {
        $dotnetTools = Join-Path $env:USERPROFILE '.dotnet\tools'
        if (Test-Path $dotnetTools) {
            $env:Path = "$dotnetTools;$env:Path"
        }
    }

    Write-Host '==> Building release binary (locked)...'
    cargo build --release --locked
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    $binPath = (Resolve-Path 'target\release\windfall.exe').Path
    Write-Host "==> Verifying release binary via cross-process E2E: $binPath"
    $env:WINDFALL_RELEASE_BIN = $binPath
    cargo test -p windfall-cli --test e2e_fixture
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    $hash = (Get-FileHash -Path $binPath -Algorithm SHA256).Hash.ToLowerInvariant()
    Write-Host "==> SHA256 (windfall.exe): $hash"

    $wix = Get-Command wix -ErrorAction SilentlyContinue
    if ($wix) {
        $msiOut = 'target\release\windfall.msi'
        Write-Host "==> Building MSI installer: $msiOut"
        & $wix.Source build -arch x64 'packaging\windfall.wxs' -o $msiOut
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        $msiHash = (Get-FileHash -Path $msiOut -Algorithm SHA256).Hash.ToLowerInvariant()
        Write-Host "==> SHA256 (windfall.msi): $msiHash"
    } else {
        Write-Host '==> WiX v4 toolset not found on PATH; skipping MSI build.'
        Write-Host '    Install it with: dotnet tool install --global wix'
        Write-Host '    Then run:        wix build -arch x64 packaging\windfall.wxs -o target\release\windfall.msi'
    }
} finally {
    Pop-Location
}
