# Run at the repository root after npm run build and cargo build --release --locked.
$ErrorActionPreference = 'Stop'
$version = (Get-Content -Raw apps/desktop/src-tauri/tauri.conf.json | ConvertFrom-Json).version
if ($version -notmatch '^\d+\.\d+\.\d+$') { throw 'Expected stable version' }
$binary = 'target/release/sonora-desktop.exe'
if ((Get-Item $binary).VersionInfo.ProductVersion -ne $version) { throw 'Stale executable' }
$items = @($binary, 'target/release/WebView2Loader.dll', 'LICENSE')
foreach ($file in $items[0..1]) {
    $bytes = [IO.File]::ReadAllBytes((Resolve-Path $file))
    $offset = [BitConverter]::ToInt32($bytes, 60)
    if ([BitConverter]::ToUInt32($bytes,$offset) -ne 0x4550 -or
        [BitConverter]::ToUInt16($bytes,$offset+4) -ne 0x8664) { throw "Expected x64 PE $file" }
}
node -e "const fs=require('fs'),root='apps/desktop/ui/dist/assets',exe=fs.readFileSync(process.argv[1]),assets=fs.readdirSync(root).filter(n=>/\.(js|css)$/.test(n)); if(!assets.length)throw Error('missing assets');for(const n of assets)if(!exe.includes(n))throw Error('missing '+n);console.log('Embedded asset names checked',assets.length)" $binary
if ($LASTEXITCODE) { throw 'Embedded asset check failed' }
$name = "Sonora-$version-windows-x64.zip"
$out = "target/release/$name"
if (Test-Path $out) {throw "Already exists $out"}
Compress-Archive -LiteralPath $items -DestinationPath $out
Add-Type -AssemblyName System.IO.Compression.FileSystem
$zip = [IO.Compression.ZipFile]::OpenRead((Resolve-Path $out))
try {
    if ($zip.Entries.Count -ne $items.Count) {throw 'Unexpected archive contents'}
    foreach ($path in $items) {
        $entry = $zip.GetEntry((Split-Path $path -Leaf))
        $stream = $entry.Open()
        try {
            if ((Get-FileHash -Algorithm SHA256 -InputStream $stream).Hash -ne
                (Get-FileHash -Algorithm SHA256 -LiteralPath $path).Hash) {throw "Mismatch $path"}
        } finally { $stream.Dispose() }
    }
} finally { $zip.Dispose() }
$hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $out).Hash.ToLowerInvariant()
"$hash  $name" | Set-Content -Encoding Ascii -LiteralPath "$out.sha256"
Get-Content -LiteralPath "$out.sha256"
