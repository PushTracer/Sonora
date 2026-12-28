# Run only on the Sonora release host, after verifying the Windows CI artifact.
[CmdletBinding()]
param([switch]$SelfTest)
$ErrorActionPreference = 'Stop'
$dir = Join-Path $env:LOCALAPPDATA 'SonoraRelease'
$key = Join-Path $dir 'updater.key'
$pub = (Get-Content -Raw -LiteralPath 'apps/desktop/src-tauri/updater.pub').Trim()
if ($pub -cne (Get-Content -Raw -LiteralPath "$key.pub").Trim()) { throw 'Signing key mismatch' }
$version = (Get-Content -Raw -LiteralPath 'apps/desktop/src-tauri/tauri.conf.json' | ConvertFrom-Json).version
if ($version -notmatch '^\d+\.\d+\.\d+$') { throw 'Expected stable version' }
$name = "Sonora-$version-windows-x64-setup.exe"
$file = "target/release/$name"
if ($SelfTest) {
    $file = 'target/signing-test.txt'
    [IO.File]::WriteAllText((Join-Path (Get-Location) $file),'Sonora update signature check')
} else {
    if ((Get-FileHash -LiteralPath $file).Hash -ne (Get-Content -LiteralPath "$file.sha256").Split(' ')[0]) { throw 'Installer digest mismatch' }
}
# Only the Tauri signer process receives the password. Never print the command environment.
$secure = ConvertTo-SecureString (Get-Content -Raw -LiteralPath (Join-Path $dir 'pass.dpapi'))
$start = [Diagnostics.ProcessStartInfo]::new()
$start.FileName = (Get-Command node.exe).Source
$start.Arguments = "apps/desktop/ui/node_modules/@tauri-apps/cli/tauri.js signer sign --app-version $version $file"
$start.UseShellExecute = $false
$start.CreateNoWindow = $true
$start.RedirectStandardOutput = $true
$start.RedirectStandardError = $true
$start.EnvironmentVariables['TAURI_SIGNING_PRIVATE_KEY_PATH'] = $key
$start.EnvironmentVariables['TAURI_SIGNING_PRIVATE_KEY_PASSWORD'] = [Net.NetworkCredential]::new('', $secure).Password
try {
    $p = [Diagnostics.Process]::Start($start)
    $p.WaitForExit()
    if ($p.ExitCode -ne 0) { throw 'Tauri signing failed' }
} finally {
    $start.EnvironmentVariables.Remove('TAURI_SIGNING_PRIVATE_KEY_PASSWORD')
    $secure.Dispose()
}
$sig = (Get-Content -LiteralPath "$file.sig" -Raw).Trim()
$decoded = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($sig))
if (!$decoded.Contains($version)) { throw 'Missing version binding' }
if (!$SelfTest) {
    $platform = @{ url = "https://github.com/PushTracer/Sonora/releases/download/v$version/$name"; signature = $sig }
    $manifest = @{ version = $version; platforms = @{ 'windows-x86_64' = $platform } } | ConvertTo-Json -Depth 5
    [IO.File]::WriteAllText((Join-Path (Get-Location) 'target/release/latest.json'), $manifest, [Text.UTF8Encoding]::new($false))
}
Write-Output "Signed $file for version $version"
