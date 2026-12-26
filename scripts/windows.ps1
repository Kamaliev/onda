$ErrorActionPreference = 'Stop'
Set-Location "$PSScriptRoot/.."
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
