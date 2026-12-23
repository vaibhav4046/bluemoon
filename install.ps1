# Blue Moon installer for Windows 10 and 11 (x64). No administrator rights.
#
#   irm https://raw.githubusercontent.com/vaibhav4046/bluemoon/master/install.ps1 | iex
#
# It gets the latest release, checks its SHA-256, gets the speech model, and
# adds a Start menu shortcut that listens at once.
#
# For tests: BLUEMOON_SOURCE is a local bluemoon.exe, BLUEMOON_DIR is the
# install folder, and BLUEMOON_NO_EXTRAS skips the model and the shortcut.

$ErrorActionPreference = 'Stop'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$repo = 'vaibhav4046/bluemoon'
$dir = if ($env:BLUEMOON_DIR) { $env:BLUEMOON_DIR } else { Join-Path $env:LOCALAPPDATA 'Programs\BlueMoon' }
$exe = Join-Path $dir 'bluemoon.exe'
New-Item -ItemType Directory -Force -Path $dir | Out-Null
$new = Join-Path $dir 'bluemoon.exe.new'

try {
    if ($env:BLUEMOON_SOURCE) {
        Copy-Item -LiteralPath $env:BLUEMOON_SOURCE -Destination $new -Force
    } else {
        $release = Invoke-RestMethod "https://api.github.com/repos/$repo/releases/latest" -Headers @{ 'User-Agent' = 'bluemoon-install' }
        $asset = $release.assets | Where-Object name -eq 'bluemoon.exe'
        if (-not $asset -or $asset.digest -notlike 'sha256:*') { throw 'The release has no bluemoon.exe with a SHA-256 value.' }
        Write-Host "Downloading Blue Moon $($release.tag_name)..."
        $ProgressPreference = 'SilentlyContinue'
        Invoke-WebRequest $asset.browser_download_url -OutFile $new -UseBasicParsing
        $got = (Get-FileHash -LiteralPath $new -Algorithm SHA256).Hash.ToLowerInvariant()
        if ("sha256:$got" -ne $asset.digest) {
            throw "SHA-256 does not match. Expected $($asset.digest), got sha256:$got."
        }
        Write-Host 'SHA-256 is correct.'
    }

    $running = Get-Process bluemoon -ErrorAction SilentlyContinue | Where-Object Path -eq $exe
    if ($running) {
        $running | Stop-Process -Force
        # The file stays locked until the program has ended.
        $running | Wait-Process -Timeout 15 -ErrorAction Stop
    }
    Move-Item -LiteralPath $new -Destination $exe -Force
} catch {
    if (Test-Path -LiteralPath $new) { Remove-Item -LiteralPath $new -Force }
    throw
}

if (-not $env:BLUEMOON_NO_EXTRAS) {
    if ($env:BLUEMOON_SMALL_SPEECH) {
        Write-Host 'Getting the small speech model (153 MB). Speech stays on this PC.'
        & $exe speech-model install sherpa:whisper-base.en
    } else {
        Write-Host 'Getting the speech model (640 MB). Speech stays on this PC.'
        & $exe speech-model install sherpa:parakeet-v3
    }
    if ($LASTEXITCODE -ne 0) { throw 'The speech model did not install.' }
    & $exe speech-model install sherpa:silero-vad
    if ($LASTEXITCODE -ne 0) { throw 'The voice detector did not install.' }
    $link = Join-Path ([Environment]::GetFolderPath('Programs')) 'Blue Moon.lnk'
    $shortcut = (New-Object -ComObject WScript.Shell).CreateShortcut($link)
    $shortcut.TargetPath = $exe
    $shortcut.Arguments = 'start --voice'
    $shortcut.WindowStyle = 7
    $shortcut.Save()
}

Write-Host ''
Write-Host "Installed: $exe"
Write-Host 'Open "Blue Moon" from the Start menu. Then say "control mode".'
