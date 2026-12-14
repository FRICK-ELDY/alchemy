# Local-only Zenoh TLS and mTLS PKI for docker-compose.dev.web-guest-room.yml.
# Reuses a complete, valid PKI. To rotate: bring the project down, remove
# .run/web-guest-room/tls, then rerun the initializer (no OS trust-store changes).
[CmdletBinding()]
param()

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$state = Join-Path $root '.run/web-guest-room'
$tls = Join-Path $state 'tls'

if ($env:OPENSSL_BIN) {
    $openssl = (Get-Command $env:OPENSSL_BIN -CommandType Application).Source
} else {
    $command = Get-Command openssl -CommandType Application -ErrorAction SilentlyContinue
    if ($command) {
        $openssl = @($command)[0].Source
    } elseif ($env:OS -eq 'Windows_NT' -and
              (Test-Path (Join-Path $env:ProgramFiles 'Git/usr/bin/openssl.exe'))) {
        $openssl = Join-Path $env:ProgramFiles 'Git/usr/bin/openssl.exe'
    } else {
        throw 'OpenSSL is required. Set OPENSSL_BIN to the OpenSSL executable.'
    }
}

function Invoke-OpenSsl {
    # OpenSSL writes genuine errors and key-generation progress to stderr.
    # Capture both; print only failure diagnostics, never PEM file contents.
    $ErrorActionPreference = 'Continue'
    $details = & $openssl @args 2>&1
    if ($LASTEXITCODE -ne 0) {
        throw "OpenSSL $($args[0]) failed: $details"
    }
}

function Assert-TlsFiles([string]$Directory) {
    foreach ($file in @('ca-cert.pem', 'server-cert.pem', 'server-key.pem',
                        'client-ca-cert.pem', 'client-ca-key.pem')) {
        if (!(Test-Path (Join-Path $Directory $file) -PathType Leaf)) {
            throw "Incomplete dev PKI: $file is missing under $Directory."
        }
    }
    $rootCert = Join-Path $Directory 'ca-cert.pem'
    $serverCert = Join-Path $Directory 'server-cert.pem'
    Invoke-OpenSsl verify -CAfile $rootCert -purpose sslserver -verify_hostname zenohd $serverCert
    Invoke-OpenSsl verify -CAfile $rootCert -purpose sslserver -verify_ip 127.0.0.1 $serverCert
    Invoke-OpenSsl x509 -checkend 0 -noout -in (Join-Path $Directory 'client-ca-cert.pem')
}

if (Test-Path $tls) {
    Assert-TlsFiles $tls
    Write-Output $tls
    return
}

$null = New-Item -ItemType Directory -Force -Path $state
$staging = Join-Path $state ('tls-' + [guid]::NewGuid().ToString('N'))
$null = New-Item -ItemType Directory -Path $staging
try {
    if ($env:OS -eq 'Windows_NT') {
        $sid = [System.Security.Principal.WindowsIdentity]::GetCurrent().User.Value
        $null = & icacls.exe $staging /inheritance:r /grant:r "*${sid}:(OI)(CI)F"
    } else {
        & chmod 700 $staging
    }
    if ($LASTEXITCODE -ne 0) {
        throw 'Could not restrict permissions on the development PKI directory.'
    }

    Push-Location $staging
    try {
        $caConstraints = 'basicConstraints=critical,CA:TRUE,pathlen:0'
        $caUsage = 'keyUsage=critical,keyCertSign,cRLSign'
        Invoke-OpenSsl req -x509 -newkey rsa:2048 -nodes -days 365 -sha256 `
            -keyout ca-key.pem -out ca-cert.pem -subj '/CN=alchemy-web-guest-server-ca' `
            -addext $caConstraints -addext $caUsage
        Invoke-OpenSsl req -x509 -newkey rsa:2048 -nodes -days 365 -sha256 `
            -keyout client-ca-key.pem -out client-ca-cert.pem -subj '/CN=alchemy-web-guest-client-ca' `
            -addext $caConstraints -addext $caUsage
        Invoke-OpenSsl req -new -newkey rsa:2048 -nodes -sha256 `
            -keyout server-key.pem -out server.csr -subj '/CN=zenohd'
        @(
            'basicConstraints=critical,CA:FALSE'
            'keyUsage=critical,digitalSignature,keyEncipherment'
            'extendedKeyUsage=serverAuth'
            'subjectAltName=DNS:zenohd,IP:127.0.0.1'
        ) | Set-Content -Path server-ext.cnf -Encoding Ascii
        Invoke-OpenSsl x509 -req -in server.csr -CA ca-cert.pem -CAkey ca-key.pem -CAcreateserial `
            -out server-cert.pem -days 365 -sha256 -extfile server-ext.cnf
        Remove-Item -LiteralPath 'ca-key.pem', 'ca-cert.srl', 'server.csr', 'server-ext.cnf'
    } finally {
        Pop-Location
    }
    Assert-TlsFiles $staging
    [System.IO.Directory]::Move($staging, $tls)
} finally {
    if (Test-Path $staging) {
        Remove-Item -LiteralPath $staging -Recurse -Force
    }
}

Write-Output $tls
