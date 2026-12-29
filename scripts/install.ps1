#requires -Version 5.1
<#
.SYNOPSIS
  peers-team Windows x86_64 binary installer.

.EXAMPLE
  irm https://raw.githubusercontent.com/insightflo/peers-team/main/scripts/install.ps1 | iex

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File .\install.ps1 -DryRun -Version <tag>
#>
[CmdletBinding(SupportsShouldProcess = $true)]
param(
  [switch]$DryRun,
  [string]$Version = '',
  [string]$Prefix = '',
  [switch]$Uninstall
)

Set-StrictMode -Version 2.0
$ErrorActionPreference = 'Stop'

$Repo = 'insightflo/peers-team'
$ReleasesUrl = if (-not [string]::IsNullOrWhiteSpace($env:PEERS_TEAM_RELEASES_URL)) {
  $env:PEERS_TEAM_RELEASES_URL.TrimEnd('/')
} else {
  "https://github.com/$Repo/releases"
}
$Target = 'windows-x86_64'
if ([string]::IsNullOrWhiteSpace($Prefix)) {
  if ([string]::IsNullOrWhiteSpace($env:LOCALAPPDATA)) {
    throw 'LOCALAPPDATA is not set; pass -Prefix explicitly.'
  }
  $Prefix = Join-Path $env:LOCALAPPDATA 'peers-team\bin'
}

function Write-Info([string]$Message) {
  Write-Host "[install] $Message"
}

function ConvertFrom-CodePoints([int[]]$CodePoints) {
  return -join ($CodePoints | ForEach-Object { [char]$_ })
}

function Get-AssetName([string]$Tag) {
  return "peers-team-$Tag-$Target.zip"
}

function Get-ReleaseUrls([string]$Tag, [string]$Asset) {
  $base = "$ReleasesUrl/download/$Tag"
  return @{
    Download = "$base/$Asset"
    Checksum = "$base/SHA256SUMS.txt"
  }
}

function Resolve-LatestVersion([string]$BaseReleasesUrl) {
  $currentUrl = "$BaseReleasesUrl/latest"
  for ($hop = 0; $hop -lt 5; $hop++) {
    $response = $null
    try {
      $request = [System.Net.HttpWebRequest]::Create($currentUrl)
      $request.Method = 'GET'
      $request.AllowAutoRedirect = $false
      $request.Timeout = 30000
      try {
        $response = $request.GetResponse()
      } catch [System.Net.WebException] {
        $response = $_.Exception.Response
        if ($null -eq $response) { return $null }
      }
      $statusCode = [int]$response.StatusCode
      if ($statusCode -notin @(301, 302, 303, 307, 308)) {
        return $null
      }
      $location = $response.Headers['Location']
      if ([string]::IsNullOrWhiteSpace($location)) {
        return $null
      }
      $resolvedUri = New-Object System.Uri([System.Uri]$currentUrl, $location)
      $path = $resolvedUri.AbsolutePath
      if ($path -match '/releases/tag/([^/]+?)/?$') {
        $tag = $matches[1]
        if (-not [string]::IsNullOrWhiteSpace($tag) -and $tag -match '^[A-Za-z0-9._-]+$') {
          return $tag
        }
        return $null
      }
      $currentUrl = $resolvedUri.AbsoluteUri
    } catch {
      return $null
    } finally {
      if ($null -ne $response) { $response.Close() }
    }
  }
  return $null
}

function Assert-ValidTag([string]$Tag) {
  if ([string]::IsNullOrWhiteSpace($Tag) -or $Tag -notmatch '^[A-Za-z0-9._-]+$') {
    throw "Invalid release tag '$Tag' (allowed: A-Z a-z 0-9 . _ -)."
  }
}

function Get-PathSnippet([string]$BinDir) {
  return "[Environment]::SetEnvironmentVariable('Path', '$BinDir;' + [Environment]::GetEnvironmentVariable('Path','User'), 'User')"
}

function Test-PathContains([string]$BinDir) {
  $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
  $machinePath = [Environment]::GetEnvironmentVariable('Path', 'Machine')
  $combined = @($userPath, $machinePath, $env:Path) -join ';'
  foreach ($entry in ($combined -split ';')) {
    if ($entry.TrimEnd('\') -ieq $BinDir.TrimEnd('\')) { return $true }
  }
  return $false
}

function Show-Plan([string]$Tag, [string]$Asset, [hashtable]$Urls, [string]$BinDir) {
  Write-Host ''
  Write-Host '[install] DRY-RUN - zero downloads and zero writes performed.'
  Write-Host "  Version:       $Tag"
  Write-Host "  Target:        $Target"
  Write-Host "  Asset:         $Asset"
  Write-Host "  Download URL:  $($Urls.Download)"
  Write-Host "  Checksum URL:  $($Urls.Checksum)"
  Write-Host "  Install dir:   $BinDir"
  Write-Host '  Binaries:      teamd.exe peers-relay.exe peers-reporter.exe'
  if (Test-PathContains $BinDir) {
    Write-Host "  PATH:          $BinDir is already in PATH"
  } else {
    Write-Host "  PATH snippet:  $(Get-PathSnippet $BinDir)"
  }
}

function Get-ExpectedHash([string]$SumsPath, [string]$Asset) {
  foreach ($line in Get-Content -LiteralPath $SumsPath) {
    $parts = $line.Trim() -split '\s+'
    if ($parts.Count -ge 2) {
      $name = $parts[-1].TrimStart('*').TrimStart('./')
      if ($name -ieq $Asset) { return $parts[0].ToLowerInvariant() }
    }
  }
  throw "SHA256SUMS.txt did not contain an entry for $Asset"
}

function Resolve-BinaryPath([string]$Root, [string]$Name) {
  $exe = Join-Path $Root "$Name.exe"
  $plain = Join-Path $Root $Name
  if (Test-Path -LiteralPath $exe -PathType Leaf) { return $exe }
  if (Test-Path -LiteralPath $plain -PathType Leaf) { return $plain }
  throw "Archive is missing expected binary: $Name.exe"
}

if ([System.Environment]::OSVersion.Platform -ne [System.PlatformID]::Win32NT) {
  throw 'install.ps1 supports Windows x86_64 only. Use scripts/install.sh on macOS/Linux.'
}
if ([System.Environment]::Is64BitOperatingSystem -eq $false) {
  throw 'install.ps1 requires 64-bit Windows (windows-x86_64).'
}

if ($Uninstall) {
  $files = @('teamd.exe', 'peers-relay.exe', 'peers-reporter.exe', 'teamd', 'peers-relay', 'peers-reporter') | ForEach-Object { Join-Path $Prefix $_ }
  if ($DryRun) {
    Write-Host ''
    Write-Host '[install] DRY-RUN - uninstall plan only; zero writes performed.'
    foreach ($file in $files) { Write-Host "  Would remove: $file" }
    return
  }
  foreach ($file in $files) {
    if ((Test-Path -LiteralPath $file -PathType Leaf) -and $PSCmdlet.ShouldProcess($file, 'Remove peers-team binary')) {
      Remove-Item -LiteralPath $file -Force
    }
  }
  Write-Info "Removed peers-team binaries from $Prefix (configuration and data were not touched)."
  return
}

if (-not $PSBoundParameters.ContainsKey('Version') -and [string]::IsNullOrWhiteSpace($Version)) {
  if (-not [string]::IsNullOrWhiteSpace($env:PEERS_TEAM_VERSION)) {
    $Version = $env:PEERS_TEAM_VERSION
  } else {
    $Version = Resolve-LatestVersion $ReleasesUrl
    if ([string]::IsNullOrWhiteSpace($Version)) {
      # UTF-16 code points preserve the Korean message while keeping this script pure 7-bit ASCII (no BOM) for PS 5.1 irm | iex.
      $errPrefix = ConvertFrom-CodePoints @(
        0xBC1C, 0xD589, 0xB41C, 0x0020, 0xBC84, 0xC804, 0xC744, 0x0020,
        0xCC3E, 0xC9C0, 0x0020, 0xBABB, 0xD588, 0xC5B4, 0xC694, 0x002E, 0x0020
      )
      $errSuffix = ConvertFrom-CodePoints @(
        0xC73C, 0xB85C, 0x0020, 0xC801, 0xC5B4, 0x0020, 0xC8FC, 0xC138, 0xC694
      )
      throw ($errPrefix + '-Version' + $errSuffix)
    }
  }
}

Assert-ValidTag $Version

$asset = Get-AssetName $Version
$urls = Get-ReleaseUrls $Version $asset

if ($DryRun) {
  Show-Plan $Version $asset $urls $Prefix
  return
}

$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("peers-team-install-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tmp | Out-Null
try {
  $zipPath = Join-Path $tmp $asset
  $sumsPath = Join-Path $tmp 'SHA256SUMS.txt'
  Write-Info "Downloading $asset"
  Invoke-WebRequest -Uri $urls.Download -OutFile $zipPath -UseBasicParsing
  Invoke-WebRequest -Uri $urls.Checksum -OutFile $sumsPath -UseBasicParsing

  $expected = Get-ExpectedHash $sumsPath $asset
  $actual = (Get-FileHash -LiteralPath $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
  if ($actual -ne $expected) {
    throw "Checksum mismatch for $asset (expected $expected, got $actual)"
  }
  Write-Info "Checksum verified: $asset"

  $extractRoot = Join-Path $tmp 'extract'
  Expand-Archive -LiteralPath $zipPath -DestinationPath $extractRoot -Force
  $archiveRoot = Join-Path $extractRoot "peers-team-$Version-$Target"
  if (-not (Test-Path -LiteralPath $archiveRoot -PathType Container)) {
    $archiveRoot = $extractRoot
  }

  if (-not (Test-Path -LiteralPath $Prefix -PathType Container)) {
    New-Item -ItemType Directory -Path $Prefix -Force | Out-Null
  }
  foreach ($name in @('teamd', 'peers-relay', 'peers-reporter')) {
    $src = Resolve-BinaryPath $archiveRoot $name
    $dst = Join-Path $Prefix "$name.exe"
    Copy-Item -LiteralPath $src -Destination $dst -Force
  }

  Write-Host ''
  Write-Info "peers-team $Version installed successfully."
  Write-Host "  Install dir: $Prefix"
  Write-Host '  Binaries:    teamd.exe peers-relay.exe peers-reporter.exe'
  if (Test-PathContains $Prefix) {
    Write-Host '  PATH:        already configured'
  } else {
    Write-Host ''
    Write-Host 'Add the install directory to your User PATH with this opt-in one-liner:'
    Write-Host "  $(Get-PathSnippet $Prefix)"
    Write-Host 'Open a new terminal after running it.'
  }
  Write-Host ''
  Write-Host 'Next steps:'
  Write-Host '  teamd --help'
  Write-Host '  peers-relay --help'
  Write-Host '  peers-reporter --help'
} finally {
  Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}
