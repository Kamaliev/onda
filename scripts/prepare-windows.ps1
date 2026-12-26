# ort-sys copies DLLs before Cargo necessarily creates the example and test directories.
$ErrorActionPreference = 'Stop'
foreach ($dir in 'examples', 'deps', 'build/examples', 'build/deps') {
    New-Item -ItemType Directory -Force "$PSScriptRoot/../target/release/$dir" | Out-Null
}
