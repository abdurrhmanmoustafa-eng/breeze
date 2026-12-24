<#
Builds, signs and publishes a version of Breeze.

  1. Raise `version` in src-tauri/Cargo.toml, commit and push.
  2. .\scripts\release.ps1 -Notes "What is new"

Every installed Breeze finds the new version by itself within 6 hours.
-BuildOnly stops before anything is published.

The signing key is in %USERPROFILE%\.tauri\breeze.key, never in this folder.
Without that same key no installed Breeze accepts an update, so keep a copy of
it somewhere safe.
#>
param([string]$Notes = '', [string]$Key = "$env:USERPROFILE\.tauri\breeze.key", [switch]$BuildOnly)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
Set-Location $root
function Assert-Ok([string]$What) { if ($LASTEXITCODE -ne 0) { throw "$What did not work." } }

$version = [regex]::Match((Get-Content src-tauri\Cargo.toml -Raw), '(?m)^version = "([^"]+)"').Groups[1].Value
$repo = [regex]::Match((Get-Content src-tauri\tauri.conf.json -Raw), 'github\.com/([^/]+/[^/]+)/releases').Groups[1].Value
$tag = "v$version"
"Breeze $version for $repo"
if (-not (Test-Path $Key)) { throw "The signing key is not at $Key." }
if (-not $BuildOnly) {
    if (git status --porcelain) { throw 'Commit your changes first.' }
    git fetch origin --quiet; Assert-Ok 'Asking GitHub'
    if ((git rev-parse HEAD) -ne (git rev-parse '@{upstream}')) { throw 'Push your commits first.' }
    if (git ls-remote --tags origin $tag) { throw "$tag is out already. Raise the version in src-tauri/Cargo.toml." }
}

# The program must not carry the folder names of this PC.
$env:CARGO_ENCODED_RUSTFLAGS = "--remap-path-prefix=$env:USERPROFILE=~", "--remap-path-prefix=$root=breeze" -join [char]0x1f
$env:TAURI_SIGNING_PRIVATE_KEY = (Get-Content $Key -Raw).Trim()
if (-not $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD) { $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = '' }
try {
    cargo test -p breeze-core -p breeze; Assert-Ok 'Testing'
    npm run tauri -- build --config src-tauri/tauri.release.json; Assert-Ok 'Building'
} finally {
    Remove-Item Env:TAURI_SIGNING_PRIVATE_KEY, Env:CARGO_ENCODED_RUSTFLAGS -ErrorAction SilentlyContinue
}

$made = "target\release\bundle\nsis\Breeze_${version}_x64-setup.exe"
$out = 'target\release\publish'
New-Item -ItemType Directory -Force $out | Out-Null
Copy-Item $made "$out\Breeze-setup.exe"
$latest = [ordered]@{
    version   = $version
    notes     = $Notes
    pub_date  = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ')
    platforms = [ordered]@{
        'windows-x86_64' = [ordered]@{
            signature = (Get-Content "$made.sig" -Raw).Trim()
            url       = "https://github.com/$repo/releases/download/$tag/Breeze-setup.exe"
        }
    }
}
# Without a byte order mark: the updater reads plain JSON only.
[IO.File]::WriteAllText("$root\$out\latest.json", ($latest | ConvertTo-Json -Depth 5))
"Ready in $out"
if ($BuildOnly) { return }
gh release create $tag "$out\Breeze-setup.exe" "$out\latest.json" --repo $repo --title "Breeze $version" --notes $Notes; Assert-Ok 'Publishing'
