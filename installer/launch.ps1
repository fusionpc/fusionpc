<#
.SYNOPSIS
    Downloads FusionPC, checks it, and starts it, without installing anything:

        irm https://<home>/fusionpc.ps1 | iex

.DESCRIPTION
    The launcher behind the one-line start (the way WinUtil and Win11Debloat are started). It asks
    the release feed for the newest version, downloads the portable zip for this PC's processor and
    the published SHA256SUMS.txt, refuses the zip unless its SHA-256 matches, unpacks it into
    %LOCALAPPDATA%\FusionPC\Portable\<version> (reused next time when it is still intact) and starts
    the app. Nothing is installed and nothing is changed until you use FusionPC itself.

    This script is only the download step. FusionPC itself never runs PowerShell.

    Set $Repo (or -Repo) once FusionPC has its public home; until then use -Zip with a local
    package from `cargo xtask package`.

.PARAMETER Admin
    Start FusionPC as administrator (Windows asks first).

.PARAMETER Zip
    Use this local portable zip instead of downloading (its SHA256SUMS.txt must sit next to it).

.PARAMETER Repo
    The GitHub repository the releases come from, like owner/fusionpc.
#>
[CmdletBinding()]
param(
    [switch]$Admin,
    [string]$Zip,
    [string]$Repo = 'fusionpc/fusionpc'
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'   # Invoke-WebRequest is far faster without its bar.
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

function Say([string]$Text) { Write-Host "FusionPC: $Text" }
function Fail([string]$Text) { Write-Host "FusionPC: $Text" -ForegroundColor Red; throw $Text }

# --- this PC ---------------------------------------------------------------------------------
$build = [Environment]::OSVersion.Version.Build
if ($build -lt 22000) { Fail "the app needs Windows 11 (this is build $build)." }
$arch = if ($env:PROCESSOR_ARCHITEW6432 -eq 'ARM64' -or $env:PROCESSOR_ARCHITECTURE -eq 'ARM64') { 'arm64' } else { 'x64' }


function Get-Sha256([string]$Path) {
    (Get-FileHash -Algorithm SHA256 -LiteralPath $Path).Hash.ToLowerInvariant()
}

# The expected SHA-256 of $Name from a SHA256SUMS.txt text ("<hash>  <name>" per line).
function Get-ExpectedHash([string]$Sums, [string]$Name) {
    foreach ($line in $Sums -split "`r?`n") {
        $parts = $line.Trim() -split '\s+', 2
        if ($parts.Count -eq 2 -and $parts[1].TrimStart('*') -eq $Name) { return $parts[0].ToLowerInvariant() }
    }
    return $null
}

# --- get the zip -----------------------------------------------------------------------------
$work = Join-Path $env:TEMP ("FusionPC-launch-" + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $work | Out-Null
try {
    if ($Zip) {
        $zipPath = (Resolve-Path -LiteralPath $Zip).Path
        $zipName = Split-Path -Leaf $zipPath
        $sumsPath = Join-Path (Split-Path -Parent $zipPath) 'SHA256SUMS.txt'
        if (-not (Test-Path -LiteralPath $sumsPath)) { Fail "SHA256SUMS.txt is missing next to $zipName." }
        $sums = Get-Content -Raw -LiteralPath $sumsPath
    }
    else {
        Say "asking for the newest version..."
        try {
            $release = Invoke-RestMethod -UseBasicParsing -Uri "https://api.github.com/repos/$Repo/releases/latest" -Headers @{ 'User-Agent' = 'FusionPC-launcher' }
        }
        catch {
            Fail "no release of $Repo could be found (there may be none yet, or GitHub could not be reached). Use -Zip with a package from ``cargo xtask package``."
        }
        $asset = $release.assets | Where-Object { $_.name -like "fusionpc-*-windows-$arch.zip" } | Select-Object -First 1
        $sumsAsset = $release.assets | Where-Object { $_.name -eq 'SHA256SUMS.txt' } | Select-Object -First 1
        if (-not $asset -or -not $sumsAsset) { Fail "release $($release.tag_name) has no $arch package with checksums." }
        foreach ($url in @($asset.browser_download_url, $sumsAsset.browser_download_url)) {
            if (-not $url.StartsWith('https://')) { Fail "refusing a download that is not HTTPS: $url" }
        }
        $zipName = $asset.name
        $zipPath = Join-Path $work $zipName
        $sumsPath = Join-Path $work 'SHA256SUMS.txt'
        Say "downloading $zipName ($([math]::Round($asset.size / 1MB)) MB)..."
        Invoke-WebRequest -UseBasicParsing -Uri $sumsAsset.browser_download_url -OutFile $sumsPath
        Invoke-WebRequest -UseBasicParsing -Uri $asset.browser_download_url -OutFile $zipPath
        $sums = Get-Content -Raw -LiteralPath $sumsPath
        # GitHub's own digest, when it gives one, must agree too.
        if ($asset.digest -and $asset.digest -like 'sha256:*' -and $asset.digest.Substring(7).ToLowerInvariant() -ne (Get-Sha256 $zipPath)) {
            Fail "the download does not match GitHub's checksum; it was not started."
        }
    }

    # --- check it ----------------------------------------------------------------------------
    $expected = Get-ExpectedHash $sums $zipName
    if (-not $expected) { Fail "SHA256SUMS.txt does not list $zipName." }
    $actual = Get-Sha256 $zipPath
    if ($actual -ne $expected) { Fail "the download does not match its published SHA-256; it was not started." }
    Say "checksum verified."

    # --- unpack (or reuse) -------------------------------------------------------------------
    $version = [IO.Path]::GetFileNameWithoutExtension($zipName)
    $target = Join-Path $env:LOCALAPPDATA "FusionPC\Portable\$version"
    $marker = Join-Path $target '.sha256'
    $fresh = -not ((Test-Path -LiteralPath $marker) -and ((Get-Content -Raw -LiteralPath $marker).Trim() -eq $actual))
    if ($fresh) {
        if (Test-Path -LiteralPath $target) { Remove-Item -LiteralPath $target -Recurse -Force }
        $unpacked = Join-Path $work 'unpacked'
        Expand-Archive -LiteralPath $zipPath -DestinationPath $unpacked
        # The zip holds one folder named after the package; use what is inside it.
        $inner = Get-ChildItem -LiteralPath $unpacked -Directory | Select-Object -First 1
        $source = if ($inner -and (Test-Path (Join-Path $inner.FullName 'fusionpc.exe'))) { $inner.FullName } else { $unpacked }
        New-Item -ItemType Directory -Path (Split-Path -Parent $target) -Force | Out-Null
        Move-Item -LiteralPath $source -Destination $target
        Set-Content -LiteralPath $marker -Value $actual -Encoding ascii
        Say "unpacked to $target"
    }
    else {
        Say "using the copy already in $target"
    }

    $app = Join-Path $target 'fusionpc.exe'
    if (-not (Test-Path -LiteralPath $app)) { Fail "the package has no fusionpc.exe." }

    # Releases are not signed yet; once they are, the signature is checked too.
    $signature = Get-AuthenticodeSignature -LiteralPath $app
    if ($signature.Status -eq 'Valid') { Say "signed by $($signature.SignerCertificate.Subject)." }
    elseif ($signature.Status -ne 'NotSigned') { Fail "the program's signature is not valid ($($signature.Status)); it was not started." }

    # --- start -------------------------------------------------------------------------------
    Say "starting FusionPC..."
    if ($Admin) { Start-Process -FilePath $app -Verb RunAs }
    else { Start-Process -FilePath $app }
}
finally {
    Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
}
