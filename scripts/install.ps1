# Installs the Divider desktop app on Windows from GitHub Releases
# (specs/023-github-releases/contracts/install-scripts.md):
#
#   irm https://raw.githubusercontent.com/OpenWave-AppWave/Divider/main/scripts/install.ps1 | iex
#
# Windows PowerShell 5.1 or PowerShell 7; no admin rights. $env:DIVIDER_CHANNEL = 'stable' or
# 'preview' picks the channel; unset = the newest stable release, else the newest preview. The
# release list is verified with Divider's release key (a pinned minisign does the check) and every
# file with its SHA-256 from that list; nothing is written to %LOCALAPPDATA%\Divider otherwise.
# Test-only: $env:DIVIDER_INSTALL_BASE = 'file:///C:/t' (a local copy of the release layout) and,
# only together with it, $env:DIVIDER_INSTALL_MINISIGN = <program with minisign's -V -P -m -x>.
# The whole script is one function, called on the last line: a truncated download does nothing.

function Install-Divider {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    $Repo = 'OpenWave-AppWave/Divider'
    # The keys of crates/divider-client/src/update/keys.rs (release.sh github refuses otherwise).
    $KeyPrimary = 'RWQjQmKL5oMu+WCp0X3DjE1w3A1wxCxbFHFH2ZL2GweW6qCbE1oypywV'
    $KeyBackup = 'RWQelUK2d0Joabq7scibGrBWiIoq07u49oKQJLWv7SJDte+x2RZBffGD'
    $MinisignUrl = 'https://github.com/jedisct1/minisign/releases/download/0.12/minisign-0.12-win64.zip'
    $MinisignSha256 = '37b600344e20c19314b2e82813db2bfdcc408b77b876f7727889dbd46d539479'
    $Download = "https://github.com/$Repo/releases/download/"
    $TagRe = '^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-preview\.[1-9][0-9]*)?$'

    function Fail([string]$Reason) { throw "divider install: $Reason" }

    # A GET without following redirects (or with): status, two headers and the body (at most 4 MiB).
    function Send([string]$Url, [bool]$Follow) {
        $req = [Net.HttpWebRequest]::Create($Url)
        $req.AllowAutoRedirect = $Follow
        $req.UserAgent = 'divider-install'
        $req.Timeout = 60000
        $req.Accept = 'application/vnd.github+json'
        $req.Headers.Add('X-GitHub-Api-Version', '2022-11-28')
        $resp = $null
        try {
            $resp = $req.GetResponse()
        } catch {
            $ex = $_.Exception
            while ($ex -and -not ($ex -is [Net.WebException])) { $ex = $ex.InnerException }
            if ($ex) { $resp = $ex.Response }
            if (-not $resp) { Fail "cannot reach $($req.RequestUri.Host)" }
        }
        try {
            $stream = $resp.GetResponseStream()
            $buffer = New-Object IO.MemoryStream
            $chunk = New-Object byte[] 65536
            while (($n = $stream.Read($chunk, 0, $chunk.Length)) -gt 0) {
                $buffer.Write($chunk, 0, $n)
                if ($buffer.Length -gt 4194304) { Fail "$($req.RequestUri.Host) answered too much" }
            }
            return @{
                Code = [int]$resp.StatusCode
                Location = $resp.Headers['Location']
                Reset = $resp.Headers['X-RateLimit-Reset']
                RetryAfter = $resp.Headers['Retry-After']
                Body = [Text.Encoding]::UTF8.GetString($buffer.ToArray())
            }
        } finally {
            $resp.Close()
        }
    }

    function Limited($Answer) {
        $when = 'later'
        $now = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
        $at = $null
        if ($Answer.Reset) { $at = [int64]$Answer.Reset } elseif ($Answer.RetryAfter) { $at = $now + [int64]$Answer.RetryAfter }
        if ($at) { $when = 'after ' + [DateTimeOffset]::FromUnixTimeSeconds($at).LocalDateTime.ToString('HH:mm') }
        Fail "GitHub's limit for anonymous requests from this network is reached; try again $when"
    }

    # A release file to $Out (at most $Max bytes); test layouts replace GitHub.
    function Fetch([string]$Url, [string]$Out, [int64]$Max) {
        if (-not $Url.StartsWith('https://')) { Fail "$Url is not https" }
        if ($Base -and $Url.StartsWith($Download)) {
            $src = Join-Path $Base ('download\' + $Url.Substring($Download.Length).Replace('/', '\'))
            if (-not (Test-Path -LiteralPath $src -PathType Leaf)) { Fail "cannot download $Url" }
            Copy-Item -LiteralPath $src -Destination $Out
        } else {
            try { Invoke-WebRequest -UseBasicParsing -Uri $Url -OutFile $Out } catch { Fail "cannot download $Url" }
        }
        if ((Get-Item -LiteralPath $Out).Length -gt $Max) { Fail "$Url is larger than expected" }
    }

    function Sha256([string]$Path) { (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant() }

    function Ensure-Shortcut([string]$Root) {
        $programs = [Environment]::GetFolderPath('Programs')
        $shell = New-Object -ComObject WScript.Shell
        $link = $shell.CreateShortcut((Join-Path $programs 'Divider.lnk'))
        $link.TargetPath = Join-Path $Root 'Divider.exe'
        $link.WorkingDirectory = $Root
        $link.Description = 'Divider'
        $link.Save()
    }

    # 1. Channel, platform, test layout.
    $channelWanted = "$env:DIVIDER_CHANNEL"
    if ($channelWanted -notin @('', 'stable', 'preview')) { Fail 'DIVIDER_CHANNEL must be stable or preview' }
    $arch = $env:PROCESSOR_ARCHITEW6432
    if (-not $arch) { $arch = $env:PROCESSOR_ARCHITECTURE }
    if ($arch -eq 'ARM64') {
        if ([Environment]::OSVersion.Version.Build -lt 22000) { Fail 'Divider on ARM64 needs Windows 11 (x64 emulation)' }
        Write-Host 'Note: the x64 app runs under emulation on this ARM64 PC.'
    } elseif ($arch -ne 'AMD64') {
        Fail "no Divider build for $arch"
    }
    $Base = $null
    if ($env:DIVIDER_INSTALL_BASE) {
        if (-not $env:DIVIDER_INSTALL_BASE.StartsWith('file:///')) { Fail 'DIVIDER_INSTALL_BASE must be a file:/// address' }
        $Base = ([Uri]$env:DIVIDER_INSTALL_BASE).LocalPath
    }

    # 2. The install folder: an existing install updates itself.
    $root = Join-Path $env:LOCALAPPDATA 'Divider'
    if ((Test-Path -LiteralPath (Join-Path $root 'current')) -and (Test-Path -LiteralPath (Join-Path $root 'Divider.exe'))) {
        Ensure-Shortcut $root
        Write-Host "Divider is already installed in $root; it updates itself (Updates... in the app)."
        return
    }
    if ((Test-Path -LiteralPath $root) -and (Get-ChildItem -LiteralPath $root -Force | Select-Object -First 1)) {
        Fail "$root exists and is not a Divider install; move it away first"
    }

    # 3. The release tag.
    $tag = ''
    if ($channelWanted -ne 'preview') {
        if ($Base) {
            $tag = "$(Get-Content -LiteralPath (Join-Path $Base 'latest') -Raw)".Trim()
        } else {
            $a = Send "https://github.com/$Repo/releases/latest" $false
            if ($a.Code -eq 403 -or $a.Code -eq 429) { Limited $a }
            if ($a.Code -ne 302) { Fail "github.com answered $($a.Code)" }
            $releases = "https://github.com/$Repo/releases"
            if ($a.Location -eq $releases) {
                $tag = ''
            } elseif ($a.Location -and $a.Location.StartsWith("$releases/tag/")) {
                $tag = [Uri]::UnescapeDataString($a.Location.Substring("$releases/tag/".Length))
            } else {
                Fail 'github.com answered an unexpected address'
            }
        }
        if (-not $tag -and $channelWanted -eq 'stable') { Fail 'No stable release on GitHub yet' }
    }
    if (-not $tag) {
        if ($Base) {
            $text = [IO.File]::ReadAllText((Join-Path $Base 'releases.json'), [Text.Encoding]::UTF8)
        } else {
            $a = Send "https://api.github.com/repos/$Repo/releases?per_page=10" $true
            if ($a.Code -eq 403 -or $a.Code -eq 429) { Limited $a }
            if ($a.Code -ne 200) { Fail "api.github.com answered $($a.Code)" }
            $text = $a.Body
        }
        if (-not $text.TrimStart().StartsWith('[')) { Fail 'GitHub returned an unexpected release list' }
        $best = $null
        $bestKey = ''
        foreach ($r in @($text | ConvertFrom-Json)) {
            $names = @($r.assets | ForEach-Object { $_.name })
            if ($r.draft -or -not ("$($r.tag_name)" -match $TagRe)) { continue }
            if ($names -notcontains 'manifest.json' -or $names -notcontains 'manifest.json.minisig') { continue }
            $stable = 0
            $count = 0
            if ($Matches[4]) { $count = [int64]$Matches[4].Substring(9) } else { $stable = 1 }
            $key = '{0:D9}{1:D9}{2:D9}{3}{4:D9}' -f [int64]$Matches[1], [int64]$Matches[2], [int64]$Matches[3], $stable, $count
            if ($key -gt $bestKey) { $bestKey = $key; $best = "$($r.tag_name)" }
        }
        if (-not $best) { Fail 'No release on GitHub yet' }
        $tag = $best
    }
    if ($tag -notmatch $TagRe) { Fail "release tag $tag is not a Divider version" }
    $version = $tag.Substring(1)
    $channel = 'stable'
    if ($version.Contains('-preview.')) { $channel = 'preview' }

    $tmp = Join-Path ([IO.Path]::GetTempPath()) ('divider-install-' + [Guid]::NewGuid().ToString('N'))
    $staging = Join-Path $env:LOCALAPPDATA "Divider.install-$PID"
    New-Item -ItemType Directory -Path $tmp | Out-Null
    try {
        # 4-6. The signed list.
        $man = Join-Path $tmp 'manifest.json'
        $sig = Join-Path $tmp 'manifest.json.minisig'
        Fetch "$Download$tag/manifest.json" $man 1048576
        Fetch "$Download$tag/manifest.json.minisig" $sig 4096
        if ($Base -and $env:DIVIDER_INSTALL_MINISIGN) {
            $minisign = $env:DIVIDER_INSTALL_MINISIGN
        } else {
            $zip = Join-Path $tmp 'minisign.zip'
            try { Invoke-WebRequest -UseBasicParsing -Uri $MinisignUrl -OutFile $zip } catch { Fail 'cannot download minisign' }
            if ((Sha256 $zip) -ne $MinisignSha256) { Fail 'minisign does not match its fingerprint' }
            Expand-Archive -LiteralPath $zip -DestinationPath (Join-Path $tmp 'minisign')
            $minisign = Join-Path $tmp 'minisign\minisign-win64\x86_64\minisign.exe'
        }
        $verified = $null
        foreach ($key in @($KeyPrimary, $KeyBackup)) {
            $ErrorActionPreference = 'Continue'
            $out = @(& $minisign -V -P $key -m $man -x $sig 2>&1 | ForEach-Object { "$_" })
            $code = $LASTEXITCODE
            $ErrorActionPreference = 'Stop'
            if ($code -eq 0) { $verified = $out; break }
        }
        if (-not $verified) { Fail 'the release list is not signed by Divider' }
        $comment = ($verified | Where-Object { $_ -like 'Trusted comment: *' } | Select-Object -First 1)
        if ($comment) { $comment = $comment.Substring('Trusted comment: '.Length).Trim() }

        # 7. The list names this release.
        $raw = [IO.File]::ReadAllText($man, [Text.Encoding]::UTF8)
        $list = $raw | ConvertFrom-Json
        # PowerShell 7 turns date-like strings into dates: read `published` as text.
        $published = ''
        if ($raw -match '"published":\s*"([^"]+)"') { $published = $Matches[1] }
        if ($list.format -ne 1) { Fail 'the release list has an unknown format' }
        if ($list.product -ne 'divider') { Fail 'the release list is not for Divider (product)' }
        if ($list.channel -ne $channel) { Fail 'the release list is for another channel (channel)' }
        if ($list.version -ne $version) { Fail "release $tag carries the list of another version (version)" }
        if ($comment -ne "divider $channel $version $published") { Fail 'the signature belongs to another release list (trusted comment)' }

        # 8. Every file of the desktop package, checked.
        $package = @($list.packages | Where-Object { $_.kind -eq 'desktop' -and $_.platform -eq 'windows-x86_64' }) | Select-Object -First 1
        if (-not $package) { Fail "release $version has no package for windows-x86_64" }
        $desktop = @($package.files | Where-Object { $_.path -eq 'divider-desktop.exe' }) | Select-Object -First 1
        $launcher = @($package.files | Where-Object { $_.path -eq 'Divider.exe' }) | Select-Object -First 1
        if (-not $desktop -or -not $launcher) { Fail 'the release list lacks the app' }
        $id = "app-$version-" + "$($desktop.sha256)".ToLowerInvariant().Substring(0, 16)
        if (Test-Path -LiteralPath $staging) { Remove-Item -LiteralPath $staging -Recurse -Force }
        $app = Join-Path $staging $id
        New-Item -ItemType Directory -Path $app | Out-Null
        foreach ($f in $package.files) {
            $path = "$($f.path)"
            if ($path -notmatch '^[A-Za-z0-9._-]+(/[A-Za-z0-9._-]+)*$' -or $path -match '(^|/)\.\.?(/|$)') {
                Fail "the release list names an unsafe path $path"
            }
            if (-not "$($f.url)".StartsWith("$Download$tag/")) { Fail "the release list names a file outside the release: $($f.url)" }
            $dest = Join-Path $app $path.Replace('/', '\')
            New-Item -ItemType Directory -Path (Split-Path -Parent $dest) -Force | Out-Null
            Fetch "$($f.url)" $dest ([int64]$f.size)
            if ((Get-Item -LiteralPath $dest).Length -ne [int64]$f.size -or (Sha256 $dest) -ne "$($f.sha256)".ToLowerInvariant()) {
                Remove-Item -LiteralPath $dest -Force
                Fail "$(Split-Path -Leaf $path) does not match its fingerprint"
            }
        }
        Copy-Item -LiteralPath (Join-Path $app 'Divider.exe') -Destination (Join-Path $staging 'Divider.exe')
        [IO.File]::WriteAllText((Join-Path $app '.complete'), '')
        $utf8 = New-Object Text.UTF8Encoding($false)
        [IO.File]::WriteAllText((Join-Path $staging 'current.tmp'), "$id`n", $utf8)
        Move-Item -LiteralPath (Join-Path $staging 'current.tmp') -Destination (Join-Path $staging 'current')

        # 9. Into place, then the Start menu shortcut.
        if (Test-Path -LiteralPath $root) { Remove-Item -LiteralPath $root -Force }
        Move-Item -LiteralPath $staging -Destination $root
        Ensure-Shortcut $root
    } finally {
        Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
        if (Test-Path -LiteralPath $staging) { Remove-Item -LiteralPath $staging -Recurse -Force -ErrorAction SilentlyContinue }
    }
    Write-Host "Divider $version installed in $root. Start it from the Start menu (Divider)."
    Write-Host "Updates: $channel channel from GitHub."
}

try {
    Install-Divider
} catch {
    # No `exit`: under `irm | iex` it would close the PowerShell window.
    [Console]::Error.WriteLine("$($_.Exception.Message)")
    $global:LASTEXITCODE = 1
}
