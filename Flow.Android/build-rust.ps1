[CmdletBinding()]
param(
    [string]$SdkRoot = $(if ($env:ANDROID_HOME) { $env:ANDROID_HOME } else { $env:ANDROID_SDK_ROOT }),
    [string]$NdkVersion = '27.2.12479018',
    [switch]$Release
)
$ErrorActionPreference = 'Stop'
if ([string]::IsNullOrWhiteSpace($SdkRoot)) { throw 'Configura ANDROID_HOME o indica -SdkRoot.' }
$ndk = Join-Path (Join-Path $SdkRoot 'ndk') $NdkVersion
if (-not (Test-Path -LiteralPath $ndk -PathType Container)) { throw "No se encontró NDK $ndk." }
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { throw 'Instala Rust y cargo.' }
if (-not (Get-Command cargo-ndk -ErrorAction SilentlyContinue)) { throw 'Instala cargo-ndk: cargo install cargo-ndk --locked' }
$oldNdk = $env:ANDROID_NDK_HOME
$oldSdk = $env:ANDROID_HOME
$env:ANDROID_NDK_HOME = $ndk
$env:ANDROID_HOME = $SdkRoot
try {
    Push-Location (Join-Path $PSScriptRoot '..')
    try {
        rustup target add aarch64-linux-android x86_64-linux-android
        if ($LASTEXITCODE -ne 0) { throw 'Error instalando targets Rust.' }
        cargo ndk -t arm64-v8a -t x86_64 -o Flow.Android/app/src/main/jniLibs build -p flow-native --release
        if ($LASTEXITCODE -ne 0) { throw 'Error compilando las bibliotecas JNI.' }
    } finally { Pop-Location }
    Push-Location $PSScriptRoot
    try {
        $tasks = if ($Release) { @('assembleRelease') } else { @('test', 'assembleDebug', 'lintDebug') }
        if ($env:OS -eq 'Windows_NT') { & .\gradlew.bat @tasks --console=plain }
        else { & bash ./gradlew @tasks --console=plain }
        if ($LASTEXITCODE -ne 0) { throw 'Error de Gradle.' }
    } finally { Pop-Location }
} finally {
    $env:ANDROID_NDK_HOME = $oldNdk
    $env:ANDROID_HOME = $oldSdk
}
