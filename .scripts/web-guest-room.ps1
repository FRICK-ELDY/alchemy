<#
.SYNOPSIS
Starts/checks the loopback-only Web Guest room stack on Docker Desktop or Linux.
.EXAMPLE
.\.scripts\web-guest-room.ps1 -Action Up
.EXAMPLE
.\.scripts\web-guest-room.ps1 -Action ClientEnv
# In that PowerShell session, start the usual native Client and host from MainHub.
.EXAMPLE
.\.scripts\web-guest-room.ps1 -Action Url -RoomId <room-id-from-MainHub>
.EXAMPLE
.\.scripts\web-guest-room.ps1 -Action Down
# Stops only this project; keeps project data and .run/web-guest-room/tls.
#>
[CmdletBinding()]
param(
    [ValidateSet('Up', 'ClientEnv', 'Health', 'Url', 'Down')]
    [string]$Action = 'Up',

    [ValidatePattern('\A[A-Za-z0-9_-]{1,64}\z')]
    [string]$RoomId,

    # Optional: preinstalled wasm-bindgen-cli 0.2.129 and wasm32 Rust target.
    [switch]$BuildWasm,

    [ValidateRange(1, 1800)]
    [int]$WaitSeconds = 240
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$state = Join-Path $root '.run/web-guest-room'
$ca = Join-Path $state 'tls/ca-cert.pem'
$runtime = Join-Path $root 'client/web-guest/static/public/room-runtime'
$origin = 'http://127.0.0.1:4103'
$authUrl = 'http://127.0.0.1:4102'
$assetsUrl = 'http://127.0.0.1:4104'
$wt = 'https://127.0.0.1:24433/wt'
$composeArgs = @('compose', '-p', 'alchemy-web-guest-room', '-f',
                 (Join-Path $root 'docker-compose.dev.web-guest-room.yml'))
$runtimeFiles = @('web_guest_room.js', 'web_guest_room_bg.wasm')

function Invoke-Compose {
    & docker @composeArgs @args
    if ($LASTEXITCODE -ne 0) {
        throw "Compose $($args[0]) failed. Inspect project alchemy-web-guest-room; use -Action Down to stop it."
    }
}

function Build-RoomRuntime {
    $bindings = (Get-Command wasm-bindgen -CommandType Application).Source
    $version = & $bindings --version
    if ($LASTEXITCODE -ne 0 -or $version -ne 'wasm-bindgen 0.2.129') {
        throw 'wasm-bindgen-cli 0.2.129 is required (matches client/Cargo.lock).'
    }
    $target = Join-Path $root 'client/target'
    & cargo build --manifest-path (Join-Path $root 'client/Cargo.toml') --locked `
        -p alchemy-web-guest --target wasm32-unknown-unknown --release --target-dir $target
    if ($LASTEXITCODE -ne 0) { throw 'Web Guest Cargo build failed.' }
    $null = New-Item -ItemType Directory -Force -Path $runtime
    & $bindings --target web --no-typescript --out-name web_guest_room --out-dir $runtime `
        (Join-Path $target 'wasm32-unknown-unknown/release/alchemy_web_guest.wasm')
    if ($LASTEXITCODE -ne 0) { throw 'Web Guest wasm-bindgen packaging failed.' }
}

function Test-RoomRuntime {
    foreach ($file in $runtimeFiles) {
        $path = Join-Path $runtime $file
        if (!(Test-Path $path -PathType Leaf) -or (Get-Item -LiteralPath $path).Length -eq 0) {
            return $false
        }
    }
    return $true
}

function Invoke-LocalChecks([switch]$CheckRuntime) {
    Add-Type -AssemblyName System.Net.Http
    $handler = [System.Net.Http.HttpClientHandler]::new()
    $handler.UseProxy = $false
    $handler.AllowAutoRedirect = $false
    $client = [System.Net.Http.HttpClient]::new($handler)
    $client.Timeout = [TimeSpan]::FromSeconds(5)
    try {
        $paths = @("$authUrl/ready", "$origin/ready", "$assetsUrl/ready", "$origin/")
        if ($CheckRuntime) {
            $paths += @($runtimeFiles | ForEach-Object { "$origin/room-runtime/$_" })
        }
        foreach ($url in $paths) {
            try {
                $response = $client.GetAsync($url, [System.Net.Http.HttpCompletionOption]::ResponseHeadersRead).GetAwaiter().GetResult()
                try {
                    if (!$response.IsSuccessStatusCode) {
                        throw "HTTP $([int]$response.StatusCode)"
                    }
                    if ($url -eq "$origin/" -and !$response.Headers.Contains('content-security-policy')) {
                        throw 'Guest shell did not send its CSP.'
                    }
                    if ($url.StartsWith("$origin/room-runtime/") -and
                        (!$response.Headers.CacheControl -or !$response.Headers.CacheControl.NoStore)) {
                        throw 'Guest runtime did not send Cache-Control: no-store.'
                    }
                } finally {
                    $response.Dispose()
                }
            } catch {
                throw "Health check failed at ${url}: $($_.Exception.Message)"
            }
        }
    } finally {
        $client.Dispose()
    }

    $tcp = [System.Net.Sockets.TcpClient]::new()
    try {
        if (!$tcp.ConnectAsync('127.0.0.1', 7547).Wait(2000)) { throw 'Connection timed out.' }
    } catch {
        throw "Zenoh loopback port 7547 is not reachable: $($_.Exception.Message)"
    } finally {
        $tcp.Dispose()
    }
    $null = Invoke-Compose exec -T wt-gateway curl -fsS --max-time 2 http://127.0.0.1:27450/health
}

function Get-CertHash {
    # Read the running Gateway's own tmpfs; no stale hash file on the host.
    & docker @composeArgs exec -T wt-gateway openssl x509 -in /var/lib/alchemy/wt-public.pem `
        -checkend 0 -noout | Out-Null
    if ($LASTEXITCODE -ne 0) {
        throw 'Gateway certificate unavailable or expired. Restart this project with -Action Down then Up.'
    }
    $hash = ([string](Invoke-Compose exec -T wt-gateway cat /var/lib/alchemy/certhash.txt)).Trim()
    if ($hash -cnotmatch '\A[A-Za-z0-9_-]{43}\z') { throw 'Gateway certificate hash is not ready.' }
    return $hash
}

function Write-RoomUrl([string]$Hash) {
    "$origin/?s0=1&real=1&room=$RoomId&certhash=$Hash&wt=$wt"
}

if ($BuildWasm -and $Action -ne 'Up') { throw '-BuildWasm is available with -Action Up only.' }
if ($Action -eq 'Url' -and !$RoomId) { throw '-RoomId must be the room created in native Client MainHub.' }

switch ($Action) {
    'Up' {
        if ($BuildWasm) { Build-RoomRuntime }
        $null = & (Join-Path $PSScriptRoot 'init-web-guest-room-tls.ps1')
        Invoke-Compose up -d --build --wait --wait-timeout $WaitSeconds
        $hasRuntime = Test-RoomRuntime
        Invoke-LocalChecks -CheckRuntime:$hasRuntime
        $hash = Get-CertHash
        Write-Host 'READY: alchemy-web-guest-room (127.0.0.1:4102/4103/4104, 7547/tcp, 24433/udp).'
        Write-Host 'In a fresh PowerShell: run -Action ClientEnv, then launch Client and host from MainHub.'
        Write-Host 'Use -Action Url -RoomId <room-id-from-MainHub>. Stop this project with -Action Down.'
        if (!$hasRuntime) {
            Write-Warning 'Guest JS/Wasm is missing. Build/package with -BuildWasm or supply the prebuilt room-runtime files.'
        } elseif ($RoomId) {
            Write-RoomUrl $hash
        }
    }
    'ClientEnv' {
        # Explicitly configure only this process and its children; use a fresh terminal.
        if (!(Test-Path $ca -PathType Leaf)) { throw 'Run -Action Up first (Zenoh server CA is missing).' }
        $env:AUTH_URL = $authUrl
        $env:WORLD_URL = $origin
        $env:ASSETS_URL = $assetsUrl
        $env:ZENOH_CONNECT = 'tls/127.0.0.1:7547'
        $env:ZENOH_TLS_ROOT_CA = $ca
        $env:RELAY_MTLS_WORK_DIR = Join-Path $state 'native-mtls'
        $env:WORLD_MTLS = '1'
        # Scope settings to Alchemy; leave APPDATA for other programs untouched.
        # The OS vault also needs a separate service for the same username.
        $env:ALCHEMY_CLIENT_PREFS_DIR = Join-Path $state 'native-appdata/Alchemy'
        $env:ALCHEMY_REFRESH_VAULT_PROFILE = 'web-guest-room'
        foreach ($name in @('AUTH_USER', 'AUTH_PASSWORD', 'ALCHEMY_AUTH_TOKEN', 'RELAY_ALLOCATE_URL',
                            'ZENOH_TLS_CONNECT_CERT', 'ZENOH_TLS_CONNECT_KEY')) {
            Remove-Item "Env:$name" -ErrorAction SilentlyContinue
        }
        Write-Host 'Client environment configured. Launch Client from this terminal and host from MainHub.'
    }
    'Health' {
        Invoke-LocalChecks -CheckRuntime:(Test-RoomRuntime)
        $null = Get-CertHash
        Write-Host 'READY: Auth, World, Assets, Guest shell, Zenoh TCP and Gateway/Agent health.'
        if (!(Test-RoomRuntime)) { Write-Warning 'Guest JS/Wasm is missing; URL is not ready.' }
    }
    'Url' {
        if (!(Test-RoomRuntime)) { throw 'Guest JS/Wasm is missing. Run -Action Up -BuildWasm or supply prebuilt artifacts.' }
        Invoke-LocalChecks -CheckRuntime
        Write-RoomUrl (Get-CertHash)
    }
    'Down' {
        Invoke-Compose down
    }
}
