# Use a Visual Studio Developer PowerShell with the matching Windows SDK and WDK.
$ErrorActionPreference = 'Stop'
Set-Location "$PSScriptRoot/.."
python drivers/windows/prepare.py
if ($LASTEXITCODE) { exit $LASTEXITCODE }
$project = "target/wdk/RustCusterAudio/RustCusterAudio.vcxproj"
msbuild $project /m /t:Rebuild /p:Platform=x64 /p:Configuration=Release /p:SignMode=Off
if ($LASTEXITCODE) { exit $LASTEXITCODE }
$sys = Get-ChildItem target/wdk -Filter RustCusterAudio.sys -Recurse | Select-Object -First 1
if (!$sys) { throw 'Driver binary missing' }
Write-Host "Unsigned development driver at $($sys.FullName)"
