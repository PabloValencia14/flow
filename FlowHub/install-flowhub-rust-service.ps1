[CmdletBinding()]
param(
    [Parameter(Mandatory=$true)][string]$Binary,
    [string]$AppRoot = 'C:\FlowHubRust',
    [string]$ServiceName = 'FlowHubRust',
    [int]$Port = 8791
)
$ErrorActionPreference = 'Stop'
# Install an isolated instance only. Never replace the original FlowHub service or database.
if ($ServiceName -eq 'FlowHub' -or $Port -eq 8790) { throw 'Usa otro nombre y puerto para la validación aislada.' }
if ($ServiceName -notmatch '^[A-Za-z0-9_-]+$') { throw 'Nombre de servicio no válido.' }
if ($Port -lt 1024 -or $Port -gt 65535) { throw 'Puerto no válido.' }
if (-not (Test-Path -LiteralPath $Binary -PathType Leaf)) { throw 'No se encuentra flow-hub.exe.' }
$root = [IO.Path]::GetFullPath($AppRoot)
if ($root.TrimEnd('\') -ieq 'C:\FlowHub') { throw 'No utilices el directorio del servicio original.' }
if (Get-Service -Name $ServiceName -ErrorAction SilentlyContinue) { throw 'El servicio ya existe. Deténlo y realiza una actualización explícita.' }
New-Item -ItemType Directory -Force -Path $root | Out-Null
$exe = Join-Path $root 'flow-hub.exe'
$config = Join-Path $root 'appsettings.json'
if ((Test-Path $exe) -or (Test-Path $config) -or (Test-Path (Join-Path $root 'data'))) { throw 'Selecciona un directorio de pruebas vacío.' }
Copy-Item -LiteralPath $Binary -Destination $exe
$json = @{ FlowHub = @{ Urls = "http://127.0.0.1:$Port"; DataRoot = (Join-Path $root 'data'); KnowledgeRoot = (Join-Path $root 'knowledge') } } | ConvertTo-Json -Depth 4
[IO.File]::WriteAllText($config, $json, [Text.UTF8Encoding]::new($false))
$servicePath = '"{0}" --service {1}' -f $exe, $ServiceName
New-Service -Name $ServiceName -BinaryPathName $servicePath -DisplayName 'FlowHub Rust (validation)' -StartupType Manual | Out-Null
# An existing machine FLOW_HUB_* variable can override configuration. Set
# per-service roots and listener to guarantee that the test cannot open production.
$key = "HKLM:\SYSTEM\CurrentControlSet\Services\$ServiceName"
$envs = @("FLOW_HUB_URLS=http://127.0.0.1:$Port", "FLOW_HUB_DATA_ROOT=$(Join-Path $root 'data')", "FLOW_HUB_DATABASE=$(Join-Path $root 'data\flow.db')", "FLOW_HUB_KNOWLEDGE_ROOT=$(Join-Path $root 'knowledge')")
New-ItemProperty -Path $key -Name Environment -PropertyType MultiString -Value $envs -Force | Out-Null
try {
    Start-Service -Name $ServiceName
    $ok = $false
    for ($i=0; $i -lt 40; $i++) {
        try {
            if ((Invoke-RestMethod "http://127.0.0.1:$Port/healthz" -TimeoutSec 2).status -eq 'ok') { $ok=$true; break }
        } catch { }
        Start-Sleep -Milliseconds 250
    }
    if (-not $ok) { throw 'El servidor Rust no respondió a healthz.' }
    Write-Host "Instancia aislada de FlowHub Rust: http://127.0.0.1:$Port"
} catch {
    Stop-Service -Name $ServiceName -ErrorAction SilentlyContinue
    throw
}
