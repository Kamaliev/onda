$ErrorActionPreference = 'Stop'
Set-Location "$PSScriptRoot/.."
& "$PSScriptRoot/prepare-windows.ps1"
cargo build --locked --release
if ($LASTEXITCODE) { exit $LASTEXITCODE }
$dir = "target/release/Onda-win64"
New-Item -ItemType Directory -Force "$dir/models" | Out-Null
Copy-Item target/release/rustcuster.exe "$dir/Onda.exe"
Copy-Item README.md $dir
Copy-Item models/*.onnx, models/LICENSE "$dir/models"
New-Item -ItemType Directory -Force "$dir/models/voice" | Out-Null
Copy-Item models/voice/* "$dir/models/voice"
Get-ChildItem target/release/*.dll | ForEach-Object { Copy-Item $_.FullName $dir }
Compress-Archive -Path $dir -DestinationPath "$dir.zip" -Force

$compiler = Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6\ISCC.exe'
if (!(Test-Path $compiler)) {
    choco install innosetup --yes --no-progress
    if ($LASTEXITCODE) { exit $LASTEXITCODE }
}
$version = (Get-Content Cargo.toml | Select-String '^version\s*=\s*"([^"]+)"').Matches[0].Groups[1].Value
& $compiler "/DAppVersion=$version" scripts/onda.iss
if ($LASTEXITCODE) { exit $LASTEXITCODE }
