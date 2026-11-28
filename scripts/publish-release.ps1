# Builds Kaysan Launcher on this PC and publishes it as the newest GitHub release.
#
#   powershell -ExecutionPolicy Bypass -File scripts\publish-release.ps1
#
# Same model as AzureCTL: each release has exactly one asset, KaysanLauncher.exe.
# The launcher's updater reads its size and SHA-256 digest from GitHub's release API,
# so there are no installers, manifests, checksum files or signing keys.
# Only the newest release is kept; Git tags and history are preserved.
#
# Before running: bump the version in src-tauri/tauri.conf.json, src-tauri/Cargo.toml
# and package.json, commit, and push to origin/main.
param([switch]$SkipBuild)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$repo = 'kaysanna/kaysanlauncher'
$assetName = 'KaysanLauncher.exe'

# ── version checks ──
$version = [Version](Get-Content -Raw (Join-Path $root 'src-tauri/tauri.conf.json') | ConvertFrom-Json).version
$cargo = (Select-String -LiteralPath (Join-Path $root 'src-tauri/Cargo.toml') -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
$npm = (Get-Content -Raw (Join-Path $root 'package.json') | ConvertFrom-Json).version
if ([Version]$cargo -ne $version -or [Version]$npm -ne $version) {
    throw "Versions differ: tauri.conf.json $version, Cargo.toml $cargo, package.json $npm"
}
$tag = 'v' + $version.ToString(3)

# ── the release must be exactly what is on GitHub ──
git -C $root fetch -q origin
if (git -C $root status --porcelain --untracked-files=no) { throw 'Commit your changes before releasing.' }
$commit = (git -C $root rev-parse HEAD).Trim()
$remote = (git -C $root rev-parse origin/main).Trim()
if ($commit -ne $remote) { throw 'Push to origin/main before releasing (HEAD differs from origin/main).' }

# ── build ──
$exe = Join-Path (Join-Path $root 'publish') $assetName
if (-not $SkipBuild) {
    Push-Location $root
    try {
        npm run tauri build -- --no-bundle
        if ($LASTEXITCODE -ne 0) { throw 'Build failed.' }
    } finally { Pop-Location }
    New-Item -ItemType Directory -Force (Join-Path $root 'publish') | Out-Null
    Copy-Item -LiteralPath (Join-Path $root 'src-tauri/target/release/kaysanlauncher.exe') -Destination $exe -Force
}
if (-not (Test-Path -LiteralPath $exe)) { throw "Missing $exe" }

# ── GitHub token: GITHUB_TOKEN, then gh, then the git credential helper ──
$token = $env:GITHUB_TOKEN
if (-not $token) {
    $gh = Get-Command gh -ErrorAction SilentlyContinue
    if (-not $gh -and (Test-Path 'C:\Program Files\GitHub CLI\gh.exe')) { $gh = 'C:\Program Files\GitHub CLI\gh.exe' }
    if ($gh) { $token = (& $gh auth token 2>$null) }
}
if (-not $token) {
    $lines = "protocol=https`nhost=github.com`nusername=kaysanna`n`n" | git -c credential.interactive=never credential fill
    $passwordLine = $lines | Where-Object { $_ -like 'password=*' } | Select-Object -First 1
    if ($passwordLine) { $token = $passwordLine.Substring(9) }
}
if (-not $token) { throw 'GitHub authentication is required (run gh auth login).' }

$headers = @{ Authorization = ('Bearer ' + $token); Accept = 'application/vnd.github+json'; 'X-GitHub-Api-Version' = '2022-11-28'; 'User-Agent' = 'KaysanLauncher-release' }
$api = "https://api.github.com/repos/$repo/releases"
try {
    $releases = @(); $page = 1
    do { $batch = Invoke-RestMethod ($api + '?per_page=100&page=' + $page) -Headers $headers; $releases += @($batch); $page++ } while ($batch.Count -eq 100)
    foreach ($existing in $releases) {
        if (-not $existing.draft -and -not $existing.prerelease) {
            $other = [Version]($existing.tag_name.TrimStart('v'))
            if ($other -gt $version) { throw 'A newer version is already published; refusing to replace it.' }
            if ($other -eq $version) { throw "$tag is already published. Bump the version first." }
        }
    }
    $release = $releases | Where-Object { $_.tag_name -eq $tag } | Select-Object -First 1
    if (-not $release) {
        $body = @{
            tag_name = $tag; target_commitish = $commit; name = ('Kaysan Launcher ' + $version.ToString(3)); draft = $true; prerelease = $false
            body = 'Download KaysanLauncher.exe and run it. No installer needed. The launcher updates itself and never touches your server saves or game folders.'
        } | ConvertTo-Json
        $release = Invoke-RestMethod $api -Method Post -Headers $headers -ContentType 'application/json' -Body $body
    }
    $asset = @($release.assets) | Where-Object { $_.name -eq $assetName } | Select-Object -First 1
    if (-not $asset) {
        $upload = ($release.upload_url -split '\{')[0] + '?name=' + $assetName
        $asset = Invoke-RestMethod $upload -Method Post -Headers $headers -ContentType 'application/octet-stream' -InFile $exe
    }
    $hash = (Get-FileHash -LiteralPath $exe).Hash.ToLowerInvariant()
    if ($asset.size -ne (Get-Item -LiteralPath $exe).Length -or $asset.digest -ne ('sha256:' + $hash)) {
        throw 'Uploaded EXE verification failed; no old release was deleted.'
    }
    $release = Invoke-RestMethod ($api + '/' + $release.id) -Headers $headers
    if (@($release.assets).Count -ne 1 -or $release.assets[0].name -ne $assetName) { throw 'Expected exactly one EXE asset; no old release was deleted.' }
    if ($release.draft) {
        $release = Invoke-RestMethod ($api + '/' + $release.id) -Method Patch -Headers $headers -ContentType 'application/json' -Body '{"draft":false,"make_latest":"true"}'
    }
    $latest = Invoke-RestMethod ($api + '/latest') -Headers $headers
    if ($latest.id -ne $release.id) { throw 'Latest release feed does not match; no old release was deleted.' }
    foreach ($old in $releases) {
        if ($old.id -ne $release.id -and -not $old.draft -and $old.published_at -le $release.published_at) {
            Invoke-RestMethod ($api + '/' + $old.id) -Method Delete -Headers $headers | Out-Null
            Write-Output ('Removed older release ' + $old.tag_name + '; Git tag retained')
        }
    }
    Write-Output ('Published ' + $release.html_url + ' with ' + $assetName + ' only')
} finally { $headers.Authorization = $null; $token = $null; $lines = $null; $passwordLine = $null }
