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

    $binPath = (Resolve-Path 'target\release\bluemoon.exe').Path
    Write-Host "==> Verifying release binary via cross-process E2E: $binPath"
    $env:BLUEMOON_RELEASE_BIN = $binPath
    cargo test -p bluemoon-cli --test e2e_fixture
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    $hash = (Get-FileHash -Path $binPath -Algorithm SHA256).Hash.ToLowerInvariant()
    Write-Host "==> SHA256 (bluemoon.exe): $hash"

    $wix = Get-Command wix -ErrorAction SilentlyContinue
    $msiOut = 'target\release\bluemoon.msi'
    if ($wix) {
        Write-Host "==> Building MSI installer: $msiOut"
        & $wix.Source build -arch x64 'packaging\bluemoon.wxs' -o $msiOut
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        $msiHash = (Get-FileHash -Path $msiOut -Algorithm SHA256).Hash.ToLowerInvariant()
        Write-Host "==> SHA256 (bluemoon.msi): $msiHash"
    } else {
        Write-Host '==> WiX v4 toolset not found on PATH; skipping MSI build.'
        Write-Host '    Install it with: dotnet tool install --global wix'
        Write-Host '    Then run:        wix build -arch x64 packaging\bluemoon.wxs -o target\release\bluemoon.msi'
    }

    $artifacts = @($binPath)
    if (Test-Path $msiOut) { $artifacts += (Resolve-Path $msiOut).Path }
    & (Join-Path $PSScriptRoot 'sign-release.ps1') @artifacts
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
} finally {
    Pop-Location
}
