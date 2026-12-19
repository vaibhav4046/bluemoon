# Signs release artifacts with Authenticode when a certificate is configured.
#
#   $env:WINDFALL_SIGN_CERT = '<thumbprint>'          # certificate in the user store
#   # or
#   $env:WINDFALL_SIGN_PFX = 'C:\path\to\cert.pfx'
#   $env:WINDFALL_SIGN_PASSWORD = '<password>'
#
# Uses signtool.exe from the Windows SDK when it is installed, and falls back
# to PowerShell's Set-AuthenticodeSignature for a certificate in the store.
# Without either variable it prints how to enable signing and exits 0, so the
# release build stays reproducible on machines without a certificate.
param(
    [Parameter(ValueFromRemainingArguments = $true)]
    [string[]]$Files
)

$ErrorActionPreference = 'Stop'

$cert = $env:WINDFALL_SIGN_CERT
$pfx = $env:WINDFALL_SIGN_PFX
$pfxPassword = $env:WINDFALL_SIGN_PASSWORD

if (-not $cert -and -not $pfx) {
    Write-Host '==> Not signing: no certificate configured.'
    Write-Host '    Set WINDFALL_SIGN_CERT (thumbprint) or WINDFALL_SIGN_PFX (+ WINDFALL_SIGN_PASSWORD) to sign.'
    exit 0
}

$signtool = (Get-Command signtool.exe -ErrorAction SilentlyContinue).Source
if (-not $signtool) {
    $sdkBin = Get-ChildItem 'C:\Program Files (x86)\Windows Kits\10\bin' -Directory -ErrorAction SilentlyContinue |
        Sort-Object Name -Descending | Select-Object -First 1
    if ($sdkBin) {
        $candidate = Join-Path $sdkBin.FullName 'x64\signtool.exe'
        if (Test-Path $candidate) { $signtool = $candidate }
    }
}

if (-not $signtool) {
    if ($pfx) {
        Write-Error 'signtool.exe is required to sign with a PFX file (install the Windows SDK).'
        exit 1
    }
    $certificate = Get-ChildItem Cert:\CurrentUser\My\$cert -ErrorAction SilentlyContinue
    if (-not $certificate) {
        Write-Error "no certificate with thumbprint $cert in Cert:\CurrentUser\My"
        exit 1
    }
    Write-Host '==> signtool.exe not found; using PowerShell Authenticode signing.'
    foreach ($file in $Files) {
        if (-not (Test-Path $file)) {
            Write-Error "cannot sign missing file: $file"
            exit 1
        }
        $result = Set-AuthenticodeSignature -FilePath $file -Certificate $certificate `
            -TimestampServer 'http://timestamp.digicert.com'
        switch ($result.Status) {
            'Valid' { Write-Host "==> Signed and verified: $file" }
            'UnknownError' {
                if ($result.SignerCertificate) {
                    Write-Host "==> Signed: $file (the certificate is not trusted on this machine)"
                } else {
                    Write-Error "signing failed for ${file}: $($result.StatusMessage)"
                    exit 1
                }
            }
            default {
                Write-Error "signing failed for ${file}: $($result.StatusMessage)"
                exit 1
            }
        }
    }
    exit 0
}

foreach ($file in $Files) {
    if (-not (Test-Path $file)) {
        Write-Error "cannot sign missing file: $file"
        exit 1
    }
    if ($pfx) {
        & $signtool sign /f $pfx /p $pfxPassword /fd sha256 /tr http://timestamp.digicert.com /td sha256 $file
    } else {
        & $signtool sign /sha1 $cert /fd sha256 /tr http://timestamp.digicert.com /td sha256 $file
    }
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    & $signtool verify /pa $file | Out-Null
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    Write-Host "==> Signed and verified: $file"
}
exit 0
