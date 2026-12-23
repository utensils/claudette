# Claudette dev launcher for Windows (scripts/dev.sh for PowerShell): builds the
# desktop app, the claudette CLI and the voice worker in debug, probes a free
# port for the app's automation server (--debug-port) and runs the app.
#
#   .\scripts\dev.ps1 [--new] [-- APP_ARGS...]
#   .\scripts\dev.ps1 --clean
#
# --new    run as a fresh user: CLAUDETTE_HOME, CLAUDETTE_DATA_DIR and
#          CLAUDE_CONFIG_DIR point into a per-PID folder under %TEMP%, removed
#          on exit.
# --clean  delete everything under %TEMP%\claudette-dev\ and exit.
#
# CLAUDETTE_DEBUG_PORT_BASE sets the first port probed (default 19432);
# CLAUDETTE_DEV_NO_VOICE=1 skips the voice worker.

$ErrorActionPreference = 'Stop'

$newSession = $false
$clean = $false
$appArgs = @()
for ($i = 0; $i -lt $args.Count; $i++) {
    switch ($args[$i]) {
        '--new' { $newSession = $true }
        '--clean' { $clean = $true }
        { $_ -in '-h', '--help' } {
            Write-Host 'Usage: scripts\dev.ps1 [--new] [-- APP_ARGS...] | --clean'
            exit 0
        }
        '--' {
            $appArgs += $args | Select-Object -Skip ($i + 1)
            $i = $args.Count
        }
        default { $appArgs += $args[$i] }
    }
}

$discoveryDir = Join-Path $env:TEMP 'claudette-dev'
if ($clean) {
    if ($newSession) { Write-Error '--clean runs on its own' }
    Remove-Item -LiteralPath $discoveryDir -Recurse -Force -ErrorAction SilentlyContinue
    Write-Host "removed $discoveryDir"
    exit 0
}

$repoRoot = Split-Path -Parent $PSScriptRoot
Set-Location $repoRoot

# Scoop-installed clang/llvm and cargo may only be on the registry PATH.
$env:Path = [Environment]::GetEnvironmentVariable('Path', 'Machine') + ';' +
    [Environment]::GetEnvironmentVariable('Path', 'User') + ';' + $env:Path

function Find-FreePort([int]$port) {
    $used = [System.Net.NetworkInformation.IPGlobalProperties]::GetIPGlobalProperties().GetActiveTcpListeners().Port
    while ($used -contains $port) { $port++ }
    return $port
}
$base = if ($env:CLAUDETTE_DEBUG_PORT_BASE) { [int]$env:CLAUDETTE_DEBUG_PORT_BASE } else { 19432 }
$debugPort = Find-FreePort $base

# This script runs in the caller's process: put their environment back on exit.
$claudeAuthVars = @(
    'ANTHROPIC_API_KEY', 'ANTHROPIC_AUTH_TOKEN', 'ANTHROPIC_FOUNDRY_API_KEY',
    'ANTHROPIC_UNIX_SOCKET', 'AWS_BEARER_TOKEN_BEDROCK',
    'CLAUDE_BRIDGE_OAUTH_TOKEN', 'CLAUDE_SESSION_INGRESS_TOKEN_FILE',
    'CLAUDE_TRUSTED_DEVICE_TOKEN', 'CLAUDECODE',
    'CLAUDE_CODE_API_KEY_FILE_DESCRIPTOR', 'CLAUDE_CODE_ENTRYPOINT',
    'CLAUDE_CODE_OAUTH_REFRESH_TOKEN', 'CLAUDE_CODE_OAUTH_SCOPES',
    'CLAUDE_CODE_OAUTH_TOKEN', 'CLAUDE_CODE_OAUTH_TOKEN_FILE_DESCRIPTOR',
    'CLAUDE_CODE_SESSION_ACCESS_TOKEN', 'CLAUDE_CODE_WEBSOCKET_AUTH_FILE_DESCRIPTOR'
)
$touched = @(
    'CLAUDETTE_EGUI_DEBUG_PORT', 'CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS',
    'CLAUDETTE_HOME', 'CLAUDETTE_DATA_DIR', 'CLAUDE_CONFIG_DIR', 'RUSTFLAGS'
) + $claudeAuthVars
$before = @{}
foreach ($name in $touched) { $before[$name] = [Environment]::GetEnvironmentVariable($name, 'Process') }

$discoveryFile = Join-Path $discoveryDir "$PID.json"
$sandbox = $null
try {
    if ($env:CLAUDETTE_DEV_KEEP_CLAUDE_AUTH_ENV -ne '1') {
        foreach ($name in $claudeAuthVars) { [Environment]::SetEnvironmentVariable($name, $null, 'Process') }
    }
    $env:CLAUDETTE_EGUI_DEBUG_PORT = "$debugPort"
    if (-not $env:CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS) {
        $env:CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS = if ($newSession) { '0' } else { '1' }
    }
    New-Item -ItemType Directory -Force -Path $discoveryDir | Out-Null
    if ($newSession) {
        $sandbox = Join-Path $discoveryDir "new-$PID"
        $env:CLAUDETTE_HOME = Join-Path $sandbox 'home'
        $env:CLAUDETTE_DATA_DIR = Join-Path $sandbox 'data'
        $env:CLAUDE_CONFIG_DIR = Join-Path $sandbox 'claude-config'
        New-Item -ItemType Directory -Force -Path $env:CLAUDETTE_HOME, $env:CLAUDETTE_DATA_DIR, $env:CLAUDE_CONFIG_DIR | Out-Null
        Write-Host "Fresh-user session: $sandbox"
    }

    if ((Get-Command bun -ErrorAction SilentlyContinue) -and
        -not ((Test-Path 'kit\dist\blocks.js') -and (Test-Path 'kit\node_modules\mermaid'))) {
        Push-Location kit
        bun install --frozen-lockfile
        if ($LASTEXITCODE -ne 0) { Pop-Location; exit $LASTEXITCODE }
        bun run build
        if ($LASTEXITCODE -ne 0) { Pop-Location; exit $LASTEXITCODE }
        Pop-Location
    }

    # Separate builds: one invocation would unify dependency features.
    cargo build -p claudette-cli
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    cargo build -p claudette-egui
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    if ($env:CLAUDETTE_DEV_NO_VOICE -ne '1') {
        $prevRustflags = $env:RUSTFLAGS
        try {
            # The voice worker's gemm-f16 assembly needs fullfp16 on ARM64.
            if ((rustc -vV | Out-String) -match 'host: aarch64') {
                $env:RUSTFLAGS = "$($env:RUSTFLAGS) -C target-feature=+fullfp16".Trim()
            }
            cargo build -p claudette-egui --bin claudette-voice --features voice-worker
            if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        }
        finally {
            $env:RUSTFLAGS = $prevRustflags
        }
    }

    $started = [int][Math]::Floor(((Get-Date).ToUniversalTime() - [datetime]'1970-01-01').TotalSeconds)
    $json = [ordered]@{
        pid = $PID; debug_port = $debugPort; cwd = $repoRoot
        branch = "$(git rev-parse --abbrev-ref HEAD 2>$null)"; started_at = $started
        claudette_data_dir = if ($env:CLAUDETTE_DATA_DIR) { $env:CLAUDETTE_DATA_DIR } else { Join-Path $env:APPDATA 'claudette' }
    } | ConvertTo-Json -Compress
    # No BOM: readers parse this as plain JSON.
    [IO.File]::WriteAllText($discoveryFile, $json, (New-Object System.Text.UTF8Encoding($false)))

    Write-Host "Debug port: $debugPort"
    $targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $repoRoot 'target' }
    # The app is a GUI process: piping it makes PowerShell wait for it to quit.
    & (Join-Path $targetDir 'debug\claudette-egui.exe') @appArgs | Out-Host
}
finally {
    Remove-Item -LiteralPath $discoveryFile -Force -ErrorAction SilentlyContinue
    if ($sandbox) { Remove-Item -LiteralPath $sandbox -Recurse -Force -ErrorAction SilentlyContinue }
    foreach ($name in $touched) { [Environment]::SetEnvironmentVariable($name, $before[$name], 'Process') }
}
