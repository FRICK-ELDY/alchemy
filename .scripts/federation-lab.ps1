<#
.SYNOPSIS
Manages isolated dual-site Alchemy federation lab stacks (Lab A / Lab B) on Docker.
.DESCRIPTION
Starts, checks, inspects, configures Client environment for, and stops independent
local operator sites (federation OFF) from a single Compose template
(`docker-compose.dev.federation.yml`). Never stops unrelated services and never
deletes volumes or regenerates persisted site credentials/keys.
.EXAMPLE
.\.scripts\federation-lab.ps1 -Action Check -Site Both
.EXAMPLE
.\.scripts\federation-lab.ps1 -Action Up -Site A
.EXAMPLE
.\.scripts\federation-lab.ps1 -Action Up -Site Both
.EXAMPLE
.\.scripts\federation-lab.ps1 -Action Health -Site Both
.EXAMPLE
.\.scripts\federation-lab.ps1 -Action ClientEnv -Site A
# In that fresh PowerShell window, launch the native Desktop Client.
.EXAMPLE
.\.scripts\federation-lab.ps1 -Action Down -Site B
.EXAMPLE
# s-1115: Enable B -> A exhibit federation (uses dedicated S2S token stored under .run/federation-lab/)
.\.scripts\federation-lab.ps1 -Action ExhibitEnable
.EXAMPLE
# s-1115: Verify unilateral stop (Site A immediate hide / Site B publish revoke / Site B down resilience)
.\.scripts\federation-lab.ps1 -Action ExhibitDisable -Site A
.\.scripts\federation-lab.ps1 -Action ExhibitDisable -Site B
.\.scripts\federation-lab.ps1 -Action ExhibitVerify
#>
[CmdletBinding()]
param(
    [ValidateSet('Check', 'Up', 'Health', 'ClientEnv', 'Down', 'ExhibitEnable', 'ExhibitDisable', 'ExhibitVerify')]
    [string]$Action = 'Check',

    [ValidateSet('A', 'B', 'Both')]
    [string]$Site = 'Both',

    # Explicitly rebuild the configured lab images (otherwise builds each tag once only when absent).
    [switch]$Build,

    [ValidateRange(1, 1800)]
    [int]$WaitSeconds = 240
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$root = Split-Path -Parent $PSScriptRoot
$composeFile = Join-Path $root 'docker-compose.dev.federation.yml'
$stateRoot = Join-Path $root '.run/federation-lab'

$sharedImages = [ordered]@{
    auth   = 'alchemy-lab-auth:dev'
    assets = 'alchemy-lab-assets:dev'
    world  = 'alchemy-lab-world:dev'
}

$siteCatalog = [ordered]@{
    A = [ordered]@{
        Key             = 'A'
        Label           = 'Lab A'
        Project         = 'alchemy-lab-a'
        StateDir        = Join-Path $stateRoot 'lab-a'
        EnvFile         = Join-Path $stateRoot 'lab-a/site.env'
        PrefsDir        = Join-Path $stateRoot 'lab-a/client-appdata/Alchemy'
        VaultProfile    = 'lab-a'
        AuthPort        = 4202
        WorldPort       = 4203
        AssetsPort      = 4204
        ZenohPort       = 7647
        DisplayName     = 'FRICK Lab A'
        HandleDomain    = 'a.example'
        JwtIssuer       = 'alchemy-lab-a-auth'
        JwtAudience     = 'alchemy-platform'
        SpawnIssuer     = 'alchemy-lab-a-assets'
    }
    B = [ordered]@{
        Key             = 'B'
        Label           = 'Lab B'
        Project         = 'alchemy-lab-b'
        StateDir        = Join-Path $stateRoot 'lab-b'
        EnvFile         = Join-Path $stateRoot 'lab-b/site.env'
        PrefsDir        = Join-Path $stateRoot 'lab-b/client-appdata/Alchemy'
        VaultProfile    = 'lab-b'
        AuthPort        = 4302
        WorldPort       = 4303
        AssetsPort      = 4304
        ZenohPort       = 7747
        DisplayName     = 'FRICK Lab B'
        HandleDomain    = 'b.example'
        JwtIssuer       = 'alchemy-lab-b-auth'
        JwtAudience     = 'alchemy-platform'
        SpawnIssuer     = 'alchemy-lab-b-assets'
    }
}

if ($Build -and $Action -ne 'Up') {
    throw '-Build is available with -Action Up only.'
}
if ($Action -eq 'ClientEnv' -and $Site -eq 'Both') {
    throw '-Action ClientEnv accepts -Site A or -Site B only (never Both).'
}

function Get-TargetSites([string]$Selected) {
    if ($Selected -eq 'Both') {
        return @($siteCatalog['A'], $siteCatalog['B'])
    }
    return $siteCatalog[$Selected]
}

function New-RandomHex([int]$ByteCount) {
    $bytes = New-Object byte[] $ByteCount
    $rng = [System.Security.Cryptography.RandomNumberGenerator]::Create()
    try {
        $rng.GetBytes($bytes)
    } finally {
        $rng.Dispose()
    }
    return ([System.BitConverter]::ToString($bytes) -replace '-', '').ToLowerInvariant()
}

function Read-EnvFile([string]$Path) {
    $map = @{}
    foreach ($line in Get-Content -LiteralPath $Path -Encoding UTF8) {
        $trimmed = $line.Trim()
        if ($trimmed -eq '' -or $trimmed.StartsWith('#')) { continue }
        $idx = $trimmed.IndexOf('=')
        if ($idx -lt 1) {
            throw "Malformed line in env file: $Path"
        }
        $k = $trimmed.Substring(0, $idx).Trim()
        $v = $trimmed.Substring($idx + 1).Trim()
        $map[$k] = $v
    }
    return $map
}

function Initialize-SiteEnv([System.Collections.Specialized.OrderedDictionary]$SiteDef) {
    if (Test-Path -LiteralPath $SiteDef.EnvFile -PathType Leaf) {
        return Read-EnvFile $SiteDef.EnvFile
    }

    $null = New-Item -ItemType Directory -Force -Path $SiteDef.StateDir
    $operatorId = [guid]::NewGuid().ToString().ToLowerInvariant()
    $internalToken = New-RandomHex 32
    $postgresPassword = New-RandomHex 24

    $lines = @(
        "# Generated once by federation-lab.ps1 for $($SiteDef.Label). Do not commit."
        "LAB_AUTH_IMAGE=$($sharedImages['auth'])"
        "LAB_ASSETS_IMAGE=$($sharedImages['assets'])"
        "LAB_WORLD_IMAGE=$($sharedImages['world'])"
        "LAB_AUTH_PORT=$($SiteDef.AuthPort)"
        "LAB_WORLD_PORT=$($SiteDef.WorldPort)"
        "LAB_ASSETS_PORT=$($SiteDef.AssetsPort)"
        "LAB_ZENOH_PORT=$($SiteDef.ZenohPort)"
        "LAB_OPERATOR_ID=$operatorId"
        "LAB_OPERATOR_DISPLAY_NAME=$($SiteDef.DisplayName)"
        "LAB_OPERATOR_HANDLE_DOMAIN=$($SiteDef.HandleDomain)"
        "LAB_JWT_ISSUER=$($SiteDef.JwtIssuer)"
        "LAB_JWT_AUDIENCE=$($SiteDef.JwtAudience)"
        "LAB_SPAWN_TICKET_ISSUER=$($SiteDef.SpawnIssuer)"
        "LAB_AUTH_INTERNAL_TOKEN=$internalToken"
        "LAB_POSTGRES_PASSWORD=$postgresPassword"
    )
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllLines($SiteDef.EnvFile, $lines, $utf8NoBom)
    return Read-EnvFile $SiteDef.EnvFile
}

function Get-EffectiveSiteConfig([System.Collections.Specialized.OrderedDictionary]$SiteDef) {
    $persisted = Test-Path -LiteralPath $SiteDef.EnvFile -PathType Leaf
    $envMap = if ($persisted) { Read-EnvFile $SiteDef.EnvFile } else { @{} }

    $getVal = {
        param([string]$Key, [string]$DefaultValue)
        if ($envMap.ContainsKey($Key) -and $envMap[$Key] -ne '') {
            return $envMap[$Key]
        }
        return $DefaultValue
    }

    return [ordered]@{
        Key          = $SiteDef.Key
        Label        = $SiteDef.Label
        Project      = $SiteDef.Project
        StateDir     = $SiteDef.StateDir
        EnvFile      = $SiteDef.EnvFile
        Persisted    = $persisted
        PrefsDir     = $SiteDef.PrefsDir
        VaultProfile = $SiteDef.VaultProfile
        AuthPort     = [int](& $getVal 'LAB_AUTH_PORT' ([string]$SiteDef.AuthPort))
        WorldPort    = [int](& $getVal 'LAB_WORLD_PORT' ([string]$SiteDef.WorldPort))
        AssetsPort   = [int](& $getVal 'LAB_ASSETS_PORT' ([string]$SiteDef.AssetsPort))
        ZenohPort    = [int](& $getVal 'LAB_ZENOH_PORT' ([string]$SiteDef.ZenohPort))
        OperatorId   = (& $getVal 'LAB_OPERATOR_ID' '<generated-on-first-up>')
        DisplayName  = (& $getVal 'LAB_OPERATOR_DISPLAY_NAME' $SiteDef.DisplayName)
        HandleDomain = (& $getVal 'LAB_OPERATOR_HANDLE_DOMAIN' $SiteDef.HandleDomain)
        JwtIssuer    = (& $getVal 'LAB_JWT_ISSUER' $SiteDef.JwtIssuer)
        JwtAudience  = (& $getVal 'LAB_JWT_AUDIENCE' $SiteDef.JwtAudience)
        SpawnIssuer  = (& $getVal 'LAB_SPAWN_TICKET_ISSUER' $SiteDef.SpawnIssuer)
        AuthImage    = (& $getVal 'LAB_AUTH_IMAGE' $sharedImages['auth'])
        AssetsImage  = (& $getVal 'LAB_ASSETS_IMAGE' $sharedImages['assets'])
        WorldImage   = (& $getVal 'LAB_WORLD_IMAGE' $sharedImages['world'])
        EnvMap       = $envMap
    }
}

function Invoke-Docker([string[]]$DockerArgs) {
    $prevEap = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        & docker @DockerArgs | Out-Host
        return $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $prevEap
    }
}

function Invoke-DockerCapture([string[]]$DockerArgs) {
    $prevEap = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        $lines = @(& docker @DockerArgs)
        return [ordered]@{
            ExitCode = $LASTEXITCODE
            Lines    = $lines
        }
    } finally {
        $ErrorActionPreference = $prevEap
    }
}

function Invoke-ComposeForSite([string]$Project, [string]$EnvFilePath, [string[]]$ComposeSubArgs) {
    $cmdArgs = @('compose', '-p', $Project, '--env-file', $EnvFilePath, '-f', $composeFile) + $ComposeSubArgs
    $code = Invoke-Docker $cmdArgs
    if ($code -ne 0) {
        throw "Compose $($ComposeSubArgs[0]) failed for project $Project. Use -Action Down -Site <A|B> to stop it safely."
    }
}

function Invoke-ComposeWithPlaceholderEnv([System.Collections.Specialized.OrderedDictionary]$Cfg, [string[]]$ComposeSubArgs) {
    $placeholderEnv = @{
        LAB_AUTH_IMAGE             = $Cfg.AuthImage
        LAB_ASSETS_IMAGE           = $Cfg.AssetsImage
        LAB_WORLD_IMAGE            = $Cfg.WorldImage
        LAB_AUTH_PORT              = [string]$Cfg.AuthPort
        LAB_WORLD_PORT             = [string]$Cfg.WorldPort
        LAB_ASSETS_PORT            = [string]$Cfg.AssetsPort
        LAB_ZENOH_PORT             = [string]$Cfg.ZenohPort
        LAB_OPERATOR_ID            = '00000000-0000-4000-8000-000000000000'
        LAB_OPERATOR_DISPLAY_NAME  = $Cfg.DisplayName
        LAB_OPERATOR_HANDLE_DOMAIN = $Cfg.HandleDomain
        LAB_JWT_ISSUER             = $Cfg.JwtIssuer
        LAB_JWT_AUDIENCE           = $Cfg.JwtAudience
        LAB_SPAWN_TICKET_ISSUER    = $Cfg.SpawnIssuer
        LAB_AUTH_INTERNAL_TOKEN    = 'dry-run-placeholder'
        LAB_POSTGRES_PASSWORD      = 'dry-run-placeholder'
    }
    $saved = @{}
    foreach ($k in $placeholderEnv.Keys) {
        $saved[$k] = [System.Environment]::GetEnvironmentVariable($k, 'Process')
        [System.Environment]::SetEnvironmentVariable($k, $placeholderEnv[$k], 'Process')
    }
    try {
        $cmdArgs = @('compose', '-p', $Cfg.Project, '-f', $composeFile) + $ComposeSubArgs
        $code = Invoke-Docker $cmdArgs
        if ($code -ne 0) {
            throw "Compose $($ComposeSubArgs[0]) failed for project $($Cfg.Project)."
        }
    } finally {
        foreach ($k in $placeholderEnv.Keys) {
            [System.Environment]::SetEnvironmentVariable($k, $saved[$k], 'Process')
        }
    }
}

function Test-ComposeConfigForSite([System.Collections.Specialized.OrderedDictionary]$Cfg) {
    if ($Cfg.Persisted) {
        $null = Invoke-ComposeForSite $Cfg.Project $Cfg.EnvFile @('config', '-q')
        return
    }

    # Read-only syntax validation before first Up (no files written; no secrets printed).
    Invoke-ComposeWithPlaceholderEnv $Cfg @('config', '-q')
}

function Get-ProjectPublishedLoopbackPorts([string]$Project) {
    $ports = New-Object 'System.Collections.Generic.HashSet[int]'
    $res = Invoke-DockerCapture @('ps', '--filter', "label=com.docker.compose.project=$Project", '--format', '{{.Ports}}')
    if ($res.ExitCode -ne 0) {
        throw "Failed to inspect running containers for project $Project."
    }
    foreach ($line in $res.Lines) {
        foreach ($m in [regex]::Matches([string]$line, '(?:127\.0\.0\.1|0\.0\.0\.0|\[::\]):(\d+)->')) {
            $null = $ports.Add([int]$m.Groups[1].Value)
        }
    }
    return ,$ports
}

function Get-ListeningTcpPorts {
    $ports = New-Object 'System.Collections.Generic.HashSet[int]'
    $props = [System.Net.NetworkInformation.IPGlobalProperties]::GetIPGlobalProperties()
    foreach ($ep in $props.GetActiveTcpListeners()) {
        $null = $ports.Add($ep.Port)
    }
    return ,$ports
}

function Test-SitesIsolationAndPorts([object[]]$Targets) {
    if (!(Test-Path -LiteralPath $composeFile -PathType Leaf)) {
        throw "Compose file not found: $composeFile"
    }
    $zenohCfg = Join-Path $root 'relay-server/config.lab.json5'
    if (!(Test-Path -LiteralPath $zenohCfg -PathType Leaf)) {
        throw "Lab zenohd config not found: $zenohCfg"
    }

    $verRes = Invoke-DockerCapture @('compose', 'version')
    if ($verRes.ExitCode -ne 0) {
        throw 'Docker Compose is unavailable. Start Docker Desktop in Linux container mode.'
    }

    # Always verify cross-site uniqueness across both catalog entries so A and B never collide.
    $allConfigs = @(
        (Get-EffectiveSiteConfig $siteCatalog['A']),
        (Get-EffectiveSiteConfig $siteCatalog['B'])
    )

    $seenProjects = @{}
    $seenPorts = @{}
    $seenStateDirs = @{}
    $seenPrefsDirs = @{}
    $seenVaultProfiles = @{}
    $seenOperatorIds = @{}
    $seenJwtIssuers = @{}
    $seenSpawnIssuers = @{}
    $seenInternalTokens = @{}
    $seenPostgresPasswords = @{}

    foreach ($cfg in $allConfigs) {
        if ($seenProjects.ContainsKey($cfg.Project)) {
            throw "Duplicate Compose project name: $($cfg.Project)"
        }
        $seenProjects[$cfg.Project] = $cfg.Label

        $normState = [System.IO.Path]::GetFullPath($cfg.StateDir).ToLowerInvariant()
        if ($seenStateDirs.ContainsKey($normState)) {
            throw "Duplicate state directory between $($seenStateDirs[$normState]) and $($cfg.Label): $($cfg.StateDir)"
        }
        $seenStateDirs[$normState] = $cfg.Label

        $normPrefs = [System.IO.Path]::GetFullPath($cfg.PrefsDir).ToLowerInvariant()
        if ($seenPrefsDirs.ContainsKey($normPrefs)) {
            throw "Duplicate client prefs directory between $($seenPrefsDirs[$normPrefs]) and $($cfg.Label): $($cfg.PrefsDir)"
        }
        $seenPrefsDirs[$normPrefs] = $cfg.Label

        if ($cfg.VaultProfile -cnotmatch '\A[a-z0-9-]{1,48}\z') {
            throw "Invalid vault profile name for $($cfg.Label): $($cfg.VaultProfile)"
        }
        if ($seenVaultProfiles.ContainsKey($cfg.VaultProfile)) {
            throw "Duplicate vault profile between $($seenVaultProfiles[$cfg.VaultProfile]) and $($cfg.Label): $($cfg.VaultProfile)"
        }
        $seenVaultProfiles[$cfg.VaultProfile] = $cfg.Label

        if ($seenJwtIssuers.ContainsKey($cfg.JwtIssuer)) {
            throw "Duplicate JWT issuer between $($seenJwtIssuers[$cfg.JwtIssuer]) and $($cfg.Label): $($cfg.JwtIssuer)"
        }
        $seenJwtIssuers[$cfg.JwtIssuer] = $cfg.Label

        if ($seenSpawnIssuers.ContainsKey($cfg.SpawnIssuer)) {
            throw "Duplicate SpawnTicket issuer between $($seenSpawnIssuers[$cfg.SpawnIssuer]) and $($cfg.Label): $($cfg.SpawnIssuer)"
        }
        $seenSpawnIssuers[$cfg.SpawnIssuer] = $cfg.Label

        if ($cfg.Persisted) {
            $parsedGuid = [guid]::Empty
            if (![guid]::TryParse($cfg.OperatorId, [ref]$parsedGuid)) {
                throw "Invalid LAB_OPERATOR_ID UUID in $($cfg.EnvFile)"
            }
            $normOp = $parsedGuid.ToString().ToLowerInvariant()
            if ($seenOperatorIds.ContainsKey($normOp)) {
                throw "Duplicate LAB_OPERATOR_ID between $($seenOperatorIds[$normOp]) and $($cfg.Label): $normOp"
            }
            $seenOperatorIds[$normOp] = $cfg.Label

            $internalTok = if ($cfg.EnvMap.ContainsKey('LAB_AUTH_INTERNAL_TOKEN')) { $cfg.EnvMap['LAB_AUTH_INTERNAL_TOKEN'] } else { '' }
            if ($internalTok -ne '') {
                if ($seenInternalTokens.ContainsKey($internalTok)) {
                    throw "Duplicate LAB_AUTH_INTERNAL_TOKEN between $($seenInternalTokens[$internalTok]) and $($cfg.Label) (value redacted)."
                }
                $seenInternalTokens[$internalTok] = $cfg.Label
            }

            $pgPass = if ($cfg.EnvMap.ContainsKey('LAB_POSTGRES_PASSWORD')) { $cfg.EnvMap['LAB_POSTGRES_PASSWORD'] } else { '' }
            if ($pgPass -ne '') {
                if ($seenPostgresPasswords.ContainsKey($pgPass)) {
                    throw "Duplicate LAB_POSTGRES_PASSWORD between $($seenPostgresPasswords[$pgPass]) and $($cfg.Label) (value redacted)."
                }
                $seenPostgresPasswords[$pgPass] = $cfg.Label
            }
        }

        foreach ($p in @($cfg.AuthPort, $cfg.WorldPort, $cfg.AssetsPort, $cfg.ZenohPort)) {
            if ($seenPorts.ContainsKey($p)) {
                throw "Duplicate loopback port $p between $($seenPorts[$p]) and $($cfg.Label)."
            }
            $seenPorts[$p] = $cfg.Label
        }
    }

    $listening = Get-ListeningTcpPorts
    foreach ($siteDef in $Targets) {
        $cfg = Get-EffectiveSiteConfig $siteDef
        Test-ComposeConfigForSite $cfg

        $ownPorts = Get-ProjectPublishedLoopbackPorts $cfg.Project
        foreach ($p in @($cfg.AuthPort, $cfg.WorldPort, $cfg.AssetsPort, $cfg.ZenohPort)) {
            if ($listening.Contains($p) -and !$ownPorts.Contains($p)) {
                throw "Port 127.0.0.1:$p required by $($cfg.Label) ($($cfg.Project)) is already in use by another process or project. Refusing to stop unrelated services; free or reconfigure the port before starting."
            }
        }

        Write-Host ("CHECK OK: {0} | project={1} | ports=auth:{2},world:{3},assets:{4},zenoh:{5} | vault={6} | operator_id={7} | env={8}" -f `
            $cfg.Label, $cfg.Project, $cfg.AuthPort, $cfg.WorldPort, $cfg.AssetsPort, $cfg.ZenohPort, `
            $cfg.VaultProfile, $cfg.OperatorId, $(if ($cfg.Persisted) { 'persisted' } else { 'pending-first-up' }))
    }
}

function Test-DockerImageExists([string]$ImageTag) {
    if ([string]::IsNullOrWhiteSpace($ImageTag) -or $ImageTag.StartsWith('-')) {
        return $false
    }
    $prevEap = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        $inspectArgs = @('image', 'inspect', '--format', '{{.Id}}', '--', $ImageTag)
        $null = & docker @inspectArgs 2>$null
        return ($LASTEXITCODE -eq 0)
    } finally {
        $ErrorActionPreference = $prevEap
    }
}

function Ensure-SharedImagesBuilt([object[]]$Targets, [switch]$ForceBuild) {
    $builtTags = New-Object 'System.Collections.Generic.HashSet[string]'
    $builtAny = $false

    foreach ($siteDef in $Targets) {
        $cfg = Get-EffectiveSiteConfig $siteDef
        $siteImages = [ordered]@{
            auth   = $cfg.AuthImage
            assets = $cfg.AssetsImage
            world  = $cfg.WorldImage
        }

        $toBuild = @()
        foreach ($svc in $siteImages.Keys) {
            $tag = $siteImages[$svc]
            if ($builtTags.Contains($tag)) {
                continue
            }
            if ($ForceBuild -or !(Test-DockerImageExists $tag)) {
                $toBuild += $svc
            }
        }

        if ($toBuild.Count -gt 0) {
            $modeLabel = if ($ForceBuild) { 'Rebuilding' } else { 'Building missing' }
            Write-Host ("{0} lab images for {1} ({2})..." -f $modeLabel, $cfg.Label, ($toBuild -join ', '))
            Invoke-ComposeForSite $siteDef.Project $siteDef.EnvFile (@('build') + $toBuild)
            foreach ($svc in $toBuild) {
                $null = $builtTags.Add($siteImages[$svc])
            }
            $builtAny = $true
        }
    }

    if (!$builtAny) {
        Write-Host 'Using existing pinned lab images (pass -Build to rebuild).'
    }
}

function Get-FirstJwksKid($JwksDoc, [string]$SiteLabel, [string]$ServiceName) {
    if ($null -eq $JwksDoc -or !($JwksDoc.PSObject.Properties.Name -contains 'keys')) {
        throw "$SiteLabel $ServiceName JWKS response is missing 'keys'."
    }
    $keys = @($JwksDoc.keys)
    if ($keys.Count -lt 1 -or $null -eq $keys[0] -or !($keys[0].PSObject.Properties.Name -contains 'kid')) {
        throw "$SiteLabel $ServiceName JWKS contains no signing key with 'kid'."
    }
    $kid = [string]($keys[0].kid)
    if ([string]::IsNullOrWhiteSpace($kid)) {
        throw "$SiteLabel $ServiceName JWKS key has empty 'kid'."
    }
    return $kid
}

function Invoke-JsonGet([System.Net.Http.HttpClient]$Client, [string]$Url) {
    $resp = $Client.GetAsync($Url).GetAwaiter().GetResult()
    try {
        $body = $resp.Content.ReadAsStringAsync().GetAwaiter().GetResult()
        if (!$resp.IsSuccessStatusCode) {
            throw "HTTP $([int]$resp.StatusCode) at $Url"
        }
        return (ConvertFrom-Json -InputObject $body)
    } finally {
        $resp.Dispose()
    }
}

function Invoke-SiteHealth([System.Collections.Specialized.OrderedDictionary]$SiteDef) {
    $cfg = Get-EffectiveSiteConfig $SiteDef
    if (!$cfg.Persisted) {
        throw "$($cfg.Label) has not been initialized yet ($($cfg.EnvFile) missing). Run -Action Up -Site $($cfg.Key) first."
    }

    Add-Type -AssemblyName System.Net.Http
    $handler = [System.Net.Http.HttpClientHandler]::new()
    $handler.UseProxy = $false
    $handler.AllowAutoRedirect = $false
    $client = [System.Net.Http.HttpClient]::new($handler)
    $client.Timeout = [TimeSpan]::FromSeconds(5)

    $authBase = "http://127.0.0.1:$($cfg.AuthPort)"
    $worldBase = "http://127.0.0.1:$($cfg.WorldPort)"
    $assetsBase = "http://127.0.0.1:$($cfg.AssetsPort)"

    try {
        foreach ($url in @("$authBase/ready", "$worldBase/ready", "$assetsBase/ready")) {
            $resp = $client.GetAsync($url, [System.Net.Http.HttpCompletionOption]::ResponseHeadersRead).GetAwaiter().GetResult()
            try {
                if (!$resp.IsSuccessStatusCode) {
                    throw "Health check failed at ${url}: HTTP $([int]$resp.StatusCode)"
                }
            } finally {
                $resp.Dispose()
            }
        }

        $authOp = Invoke-JsonGet $client "$authBase/api/v1/operator"
        $worldOp = Invoke-JsonGet $client "$worldBase/api/v1/operator"
        $assetsOp = Invoke-JsonGet $client "$assetsBase/api/v1/operator"

        foreach ($pair in @(@('auth', $authOp), @('world', $worldOp), @('assets', $assetsOp))) {
            $svcName = $pair[0]
            $op = $pair[1]
            if ($op.schema_version -ne 1) {
                throw "$($cfg.Label) $svcName /api/v1/operator unexpected schema_version: $($op.schema_version)"
            }
            if ($op.operator_id -cne $cfg.OperatorId) {
                throw "$($cfg.Label) $svcName operator_id mismatch (expected $($cfg.OperatorId), got $($op.operator_id))"
            }
            if ($op.display_name -cne $cfg.DisplayName -or $op.handle_domain -cne $cfg.HandleDomain) {
                throw "$($cfg.Label) $svcName operator metadata mismatch."
            }
        }

        $authJwks = Invoke-JsonGet $client "$authBase/.well-known/jwks.json"
        $worldJwks = Invoke-JsonGet $client "$worldBase/.well-known/jwks.json"
        $assetsJwks = Invoke-JsonGet $client "$assetsBase/.well-known/jwks.json"

        $authKid = Get-FirstJwksKid $authJwks $cfg.Label 'auth'
        $worldKid = Get-FirstJwksKid $worldJwks $cfg.Label 'world'
        $assetsKid = Get-FirstJwksKid $assetsJwks $cfg.Label 'assets'
    } finally {
        $client.Dispose()
    }

    $tcp = [System.Net.Sockets.TcpClient]::new()
    try {
        if (!$tcp.ConnectAsync('127.0.0.1', $cfg.ZenohPort).Wait(2000)) {
            throw 'Connection timed out.'
        }
    } catch {
        throw "$($cfg.Label) Zenoh loopback port $($cfg.ZenohPort) is not reachable: $($_.Exception.Message)"
    } finally {
        $tcp.Dispose()
    }

    Write-Host ("HEALTHY: {0} ({1}) | operator_id={2} | auth_kid={3} | world_kid={4} | assets_kid={5} | zenoh=127.0.0.1:{6}" -f `
        $cfg.Label, $cfg.Project, $cfg.OperatorId, $authKid, $worldKid, $assetsKid, $cfg.ZenohPort)

    return [ordered]@{
        Label      = $cfg.Label
        OperatorId = $cfg.OperatorId
        AuthKid    = $authKid
        WorldKid   = $worldKid
        AssetsKid  = $assetsKid
    }
}

function Assert-DualSiteIsolation([object[]]$Results) {
    if ($Results.Count -ne 2) { return }
    $a = $Results[0]
    $b = $Results[1]
    if ($a.OperatorId -ceq $b.OperatorId) { throw 'Isolation violation: Lab A and Lab B share operator_id.' }
    if ($a.AuthKid -ceq $b.AuthKid)       { throw 'Isolation violation: Lab A and Lab B share Auth JWKS kid.' }
    if ($a.WorldKid -ceq $b.WorldKid)     { throw 'Isolation violation: Lab A and Lab B share World JWKS kid.' }
    if ($a.AssetsKid -ceq $b.AssetsKid)   { throw 'Isolation violation: Lab A and Lab B share Assets JWKS kid.' }
    Write-Host 'ISOLATION OK: Lab A and Lab B have distinct operator_id and distinct Auth/World/Assets signing keys.'
}

$targets = @(Get-TargetSites $Site)

switch ($Action) {
    'Check' {
        Test-SitesIsolationAndPorts $targets
    }

    'Up' {
        Test-SitesIsolationAndPorts $targets
        foreach ($siteDef in $targets) {
            $null = Initialize-SiteEnv $siteDef
        }
        Ensure-SharedImagesBuilt $targets -ForceBuild:$Build

        $results = @()
        foreach ($siteDef in $targets) {
            Invoke-ComposeForSite $siteDef.Project $siteDef.EnvFile @('up', '-d', '--no-build', '--wait', '--wait-timeout', [string]$WaitSeconds)
            $results += (Invoke-SiteHealth $siteDef)
        }
        Assert-DualSiteIsolation $results
    }

    'Health' {
        $results = @()
        foreach ($siteDef in $targets) {
            $results += (Invoke-SiteHealth $siteDef)
        }
        Assert-DualSiteIsolation $results
    }

    'ClientEnv' {
        $cfg = Get-EffectiveSiteConfig $targets[0]
        $null = New-Item -ItemType Directory -Force -Path $cfg.PrefsDir

        # Scope strictly to this shell process and its child processes.
        $env:AUTH_URL = "http://127.0.0.1:$($cfg.AuthPort)"
        $env:WORLD_URL = "http://127.0.0.1:$($cfg.WorldPort)"
        $env:ASSETS_URL = "http://127.0.0.1:$($cfg.AssetsPort)"
        $env:ZENOH_CONNECT = "tcp/127.0.0.1:$($cfg.ZenohPort)"
        $env:ALCHEMY_CLIENT_PREFS_DIR = $cfg.PrefsDir
        $env:ALCHEMY_REFRESH_VAULT_PROFILE = $cfg.VaultProfile

        foreach ($name in @(
            'AUTH_USER', 'AUTH_PASSWORD', 'ALCHEMY_AUTH_TOKEN',
            'RELAY_ALLOCATE_URL', 'ZENOH_TLS_ROOT_CA',
            'ZENOH_TLS_CONNECT_CERT', 'ZENOH_TLS_CONNECT_KEY',
            'RELAY_MTLS_WORK_DIR', 'WORLD_MTLS'
        )) {
            Remove-Item "Env:$name" -ErrorAction SilentlyContinue
        }

        Write-Host ("Client environment configured for {0} (current shell only): AUTH={1}, WORLD={2}, ASSETS={3}, ZENOH={4}, VAULT={5}" -f `
            $cfg.Label, $env:AUTH_URL, $env:WORLD_URL, $env:ASSETS_URL, $env:ZENOH_CONNECT, $env:ALCHEMY_REFRESH_VAULT_PROFILE)
    }

    'Down' {
        foreach ($siteDef in $targets) {
            if (Test-Path -LiteralPath $siteDef.EnvFile -PathType Leaf) {
                # Stops only this project; keeps named volumes and site.env intact.
                Invoke-ComposeForSite $siteDef.Project $siteDef.EnvFile @('down')
            } else {
                # Always pass -f $composeFile so Down never reads an unrelated docker-compose.yml in cwd.
                $cfg = Get-EffectiveSiteConfig $siteDef
                Invoke-ComposeWithPlaceholderEnv $cfg @('down')
            }
            Write-Host "STOPPED: $($siteDef.Label) ($($siteDef.Project)); volumes and site.env preserved."
        }
    }

    'ExhibitEnable' {
        $cfgA = Get-EffectiveSiteConfig $siteCatalog['A']
        $cfgB = Get-EffectiveSiteConfig $siteCatalog['B']
        if (-not $cfgA.Persisted -or -not $cfgB.Persisted) {
            throw 'Both Lab A and Lab B must be started once (-Action Up -Site Both) before ExhibitEnable.'
        }
        $tokenPath = Join-Path $stateRoot 'exhibit-s2s.token'
        if (Test-Path -LiteralPath $tokenPath -PathType Leaf) {
            $s2sToken = (Get-Content -LiteralPath $tokenPath -Raw -Encoding UTF8).Trim()
        } else {
            $s2sToken = New-RandomHex 32
            $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
            [System.IO.File]::WriteAllText($tokenPath, $s2sToken, $utf8NoBom)
        }
        if ($s2sToken.Length -lt 32) {
            throw "Invalid S2S token in $tokenPath"
        }

        $bExportUrl = "http://host.docker.internal:$($cfgB.WorldPort)/api/v1/federation/export/exhibits"
        $bEntryUrl = "http://127.0.0.1:$($cfgB.AuthPort)"
        $aExportUrl = "http://host.docker.internal:$($cfgA.WorldPort)/api/v1/federation/export/exhibits"
        $aEntryUrl = "http://127.0.0.1:$($cfgA.AuthPort)"

        # Site B: register Site A as an authorized S2S puller with publish_exhibits=true (receive stays OFF).
        # Pass S2S secret via environment variable (-e) and --inbound-token-env so it never appears in mix CLI argv.
        Invoke-ComposeForSite $cfgB.Project $cfgB.EnvFile @(
            'exec', '-T', '-e', "ALCHEMY_FED_INBOUND_TOKEN=$s2sToken", 'world',
            'mix', 'world.federation.peer', 'upsert',
            '--operator-id', $cfgA.OperatorId,
            '--display-name', $cfgA.DisplayName,
            '--exhibit-endpoint', $aExportUrl,
            '--entry-endpoint', $aEntryUrl,
            '--inbound-token-env', 'ALCHEMY_FED_INBOUND_TOKEN',
            '--publish', '--no-receive'
        )
        # upsert never clears a stop (s-1186), so resume explicitly.
        Invoke-ComposeForSite $cfgB.Project $cfgB.EnvFile @(
            'exec', '-T', 'world', 'mix', 'world.federation.peer', 'resume',
            '--operator-id', $cfgA.OperatorId
        )

        # Site A: register Site B as a receive peer (publish stays OFF).
        Invoke-ComposeForSite $cfgA.Project $cfgA.EnvFile @(
            'exec', '-T', '-e', "ALCHEMY_FED_OUTBOUND_TOKEN=$s2sToken", 'world',
            'mix', 'world.federation.peer', 'upsert',
            '--operator-id', $cfgB.OperatorId,
            '--display-name', $cfgB.DisplayName,
            '--exhibit-endpoint', $bExportUrl,
            '--entry-endpoint', $bEntryUrl,
            '--outbound-token-env', 'ALCHEMY_FED_OUTBOUND_TOKEN',
            '--receive', '--no-publish'
        )
        Invoke-ComposeForSite $cfgA.Project $cfgA.EnvFile @(
            'exec', '-T', 'world', 'mix', 'world.federation.peer', 'resume',
            '--operator-id', $cfgB.OperatorId
        )

        Write-Host ("EXHIBIT FEDERATION ENABLED (B -> A): Site B ({0}) publishes exhibits to Site A ({1}). S2S token stored in {2} (not printed)." -f `
            $cfgB.OperatorId, $cfgA.OperatorId, $tokenPath)
        Write-Host 'Next: mark a public all_ages room on Site B with PUT /api/v1/rooms/:id/federated_exhibit {"allow_federated_exhibit":true}, then refresh Site A MainHub.'
    }

    'ExhibitDisable' {
        $cfgA = Get-EffectiveSiteConfig $siteCatalog['A']
        $cfgB = Get-EffectiveSiteConfig $siteCatalog['B']
        if ($Site -eq 'A' -or $Site -eq 'Both') {
            if ($cfgA.Persisted -and $cfgB.Persisted) {
                Invoke-ComposeForSite $cfgA.Project $cfgA.EnvFile @(
                    'exec', '-T', 'world', 'mix', 'world.federation.peer', 'suspend',
                    '--operator-id', $cfgB.OperatorId
                )
                Write-Host "SITE A IMMEDIATE STOP: suspended peer $($cfgB.OperatorId); its exhibits are hidden from Site A listings immediately."
            }
        }
        if ($Site -eq 'B' -or $Site -eq 'Both') {
            if ($cfgA.Persisted -and $cfgB.Persisted) {
                Invoke-ComposeForSite $cfgB.Project $cfgB.EnvFile @(
                    'exec', '-T', 'world', 'mix', 'world.federation.peer', 'flags',
                    '--operator-id', $cfgA.OperatorId,
                    '--publish', 'false'
                )
                Write-Host "SITE B PUBLISH REVOKED: disabled publish_exhibits for peer $($cfgA.OperatorId) (B now returns 403; A purges on next poll or TTL expiry)."
            }
        }
    }

    'ExhibitVerify' {
        $cfgA = Get-EffectiveSiteConfig $siteCatalog['A']
        $cfgB = Get-EffectiveSiteConfig $siteCatalog['B']
        Write-Host '=== s-1115 Exhibit Federation Verification Checklist ==='
        Write-Host "1. Site A peer ledger (operator=$($cfgA.OperatorId)):"
        if ($cfgA.Persisted) {
            Invoke-ComposeForSite $cfgA.Project $cfgA.EnvFile @('exec', '-T', 'world', 'mix', 'world.federation.peer', 'list')
        }
        Write-Host "2. Site B peer ledger (operator=$($cfgB.OperatorId)):"
        if ($cfgB.Persisted) {
            Invoke-ComposeForSite $cfgB.Project $cfgB.EnvFile @('exec', '-T', 'world', 'mix', 'world.federation.peer', 'list')
        }
        Write-Host '3. Client connection switch note (lab custom ports):'
        Write-Host '   - Production same-origin HTTPS (https://b.example) expands all 4 endpoints automatically.'
        Write-Host ("   - Local lab Site B uses non-default ports (Auth={0}, World={1}, Assets={2}, Zenoh={3}); after confirming the modal, adjust Advanced fields or run -Action ClientEnv -Site B to sign in on Site B." -f `
            $cfgB.AuthPort, $cfgB.WorldPort, $cfgB.AssetsPort, $cfgB.ZenohPort)
        Write-Host '4. Unilateral stop & outage drills:'
        Write-Host '   - Site A immediate stop:   .\.scripts\federation-lab.ps1 -Action ExhibitDisable -Site A'
        Write-Host '   - Site B publish revoke:   .\.scripts\federation-lab.ps1 -Action ExhibitDisable -Site B'
        Write-Host '   - Site B outage resilience: .\.scripts\federation-lab.ps1 -Action Down -Site B  (verify Site A GET /api/v1/rooms responds without delay)'
    }
}
