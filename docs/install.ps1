# domino-mcp installer for Windows x64.
#
#   irm https://nexelofficial.github.io/domino-mcp/install.ps1 | iex
#
# With options:
#
#   & ([scriptblock]::Create((irm https://nexelofficial.github.io/domino-mcp/install.ps1))) -Version v0.1.0 -AddToClaude
#
# Downloads a release from GitHub, verifies its SHA-256 checksum, installs domino-mcp.exe,
# adds the install directory to the user PATH and runs `domino-mcp doctor`. It installs no HCL
# component: domino-mcp uses the Notes client or Domino server already on this machine.

param(
    # Release tag to install (default: the latest release).
    [string]$Version = 'latest',
    # Install directory.
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA 'Programs\domino-mcp'),
    # Do not add the install directory to the user PATH.
    [switch]$NoPath,
    # Register the server with Claude Code (`claude mcp add domino --scope user`).
    [switch]$AddToClaude,
    # Do not run `domino-mcp doctor` after installing.
    [switch]$SkipDoctor,
    # Install from a release zip already on this machine (offline installs): no download.
    [string]$ArchivePath
)

$DominoMcpRepo = 'NexelOfficial/domino-mcp'

# Downloads the release archive into $Dir and verifies its checksum. Returns @(path, tag).
function Get-DominoMcpArchive([string]$Version, [string]$Dir) {
    $agent = @{ 'User-Agent' = 'domino-mcp-installer' }
    $api = if ($Version -eq 'latest') { "https://api.github.com/repos/$DominoMcpRepo/releases/latest" } else { "https://api.github.com/repos/$DominoMcpRepo/releases/tags/$Version" }
    Write-Host "Looking up release $Version of $DominoMcpRepo ..."
    try {
        $release = Invoke-RestMethod -Uri $api -Headers ($agent + @{ 'Accept' = 'application/vnd.github+json' })
    } catch {
        throw "Cannot find release '$Version' of $DominoMcpRepo ($($_.Exception.Message)). See https://github.com/$DominoMcpRepo/releases"
    }
    $zip = $release.assets | Where-Object { $_.name -like '*windows-x64.zip' } | Select-Object -First 1
    $sum = $release.assets | Where-Object { $_.name -like '*windows-x64.zip.sha256' } | Select-Object -First 1
    if (-not $zip) { throw "Release $($release.tag_name) has no windows-x64.zip asset." }

    $path = Join-Path $Dir $zip.name
    Write-Host "Downloading $($zip.name) ..."
    Invoke-WebRequest -Uri $zip.browser_download_url -OutFile $path -Headers $agent -UseBasicParsing
    if ($sum) {
        $text = (Invoke-WebRequest -Uri $sum.browser_download_url -Headers $agent -UseBasicParsing).Content
        if ($text -is [byte[]]) { $text = [Text.Encoding]::ASCII.GetString($text) }
        $expected = "$text".Trim().Split(' ')[0].ToLowerInvariant()
        $actual = (Get-FileHash -Algorithm SHA256 -Path $path).Hash.ToLowerInvariant()
        if ($expected -ne $actual) { throw "Checksum mismatch for $($zip.name): expected $expected, got $actual." }
        Write-Host 'Checksum verified.'
    } else {
        Write-Warning "Release $($release.tag_name) has no checksum file; the download was not verified."
    }
    return @($path, $release.tag_name)
}

function Install-DominoMcp {
    param([string]$Version, [string]$InstallDir, [switch]$NoPath, [switch]$AddToClaude, [switch]$SkipDoctor, [string]$ArchivePath)

    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue' # Invoke-WebRequest is much faster without the progress bar.

    if (-not [Environment]::Is64BitOperatingSystem -or $env:PROCESSOR_ARCHITECTURE -eq 'ARM64') {
        throw 'domino-mcp needs 64-bit Windows on x64 and a 64-bit Notes client or Domino server.'
    }
    # Windows PowerShell 5.1 does not enable TLS 1.2 by default.
    if ($PSVersionTable.PSVersion.Major -lt 6) {
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    }

    $tmp = Join-Path ([IO.Path]::GetTempPath()) ('domino-mcp-install-' + [Guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $tmp | Out-Null
    try {
        if ($ArchivePath) {
            $zipPath = (Resolve-Path -Path $ArchivePath).Path
            $tag = Split-Path -Leaf $zipPath
        } else {
            $zipPath, $tag = Get-DominoMcpArchive -Version $Version -Dir $tmp
        }
        $extract = Join-Path $tmp 'files'
        Expand-Archive -Path $zipPath -DestinationPath $extract -Force
        $exe = Get-ChildItem -Path $extract -Recurse -Filter 'domino-mcp.exe' | Select-Object -First 1
        if (-not $exe) { throw 'The archive does not contain domino-mcp.exe.' }

        New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null
        try {
            Get-ChildItem -Path $exe.Directory.FullName | Copy-Item -Destination $InstallDir -Recurse -Force
        } catch {
            throw "Cannot write to $InstallDir ($($_.Exception.Message)). If an MCP client is running domino-mcp, close it and run the installer again."
        }
    } finally {
        Remove-Item -Path $tmp -Recurse -Force -ErrorAction SilentlyContinue
    }

    $target = Join-Path $InstallDir 'domino-mcp.exe'
    Write-Host "Installed domino-mcp ($tag) to $target"

    if (-not $NoPath) {
        $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
        $parts = @($userPath -split ';' | Where-Object { $_ })
        if ($parts -notcontains $InstallDir) {
            [Environment]::SetEnvironmentVariable('Path', (($parts + $InstallDir) -join ';'), 'User')
            Write-Host "Added $InstallDir to your user PATH (new terminals pick it up)."
        }
        if (($env:Path -split ';') -notcontains $InstallDir) { $env:Path = "$env:Path;$InstallDir" }
    }

    if ($AddToClaude) {
        if (Get-Command claude -ErrorAction SilentlyContinue) {
            & claude mcp add domino --scope user -- $target serve
            if ($LASTEXITCODE -ne 0) { Write-Warning 'claude mcp add failed; see the message above.' }
        } else {
            Write-Warning "Claude Code (claude) is not on PATH. Register later with: claude mcp add domino --scope user -- `"$target`" serve"
        }
    }

    if (-not $SkipDoctor) {
        Write-Host ''
        Write-Host 'Running domino-mcp doctor ...'
        & $target doctor
        if ($LASTEXITCODE -ne 0) {
            Write-Warning 'doctor found a problem with the Notes setup (see above). See https://nexelofficial.github.io/domino-mcp/installation/'
        }
    }

    Write-Host ''
    Write-Host 'Next steps:'
    Write-Host "  claude mcp add domino --scope user -- `"$target`" serve   # use it from Claude Code"
    Write-Host '  domino-mcp project init --database apps/crm.nsf            # keep a design in Git'
    Write-Host '  Documentation: https://nexelofficial.github.io/domino-mcp/'
}

Install-DominoMcp -Version $Version -InstallDir $InstallDir -NoPath:$NoPath -AddToClaude:$AddToClaude -SkipDoctor:$SkipDoctor -ArchivePath $ArchivePath
