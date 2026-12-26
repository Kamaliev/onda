# Use the local Windows speech synthesizer. No microphone or external voice service.
$ErrorActionPreference = 'Stop'
Set-Location "$PSScriptRoot/.."
Add-Type -AssemblyName System.Speech
$voice = New-Object System.Speech.Synthesis.SpeechSynthesizer
try {
    $format = [System.Speech.AudioFormat.SpeechAudioFormatInfo]::new(
        48000, [System.Speech.AudioFormat.AudioBitsPerSample]::Sixteen,
        [System.Speech.AudioFormat.AudioChannel]::Mono)
    $voice.SetOutputToWaveFile("$PWD\target\phrase.wav", $format)
    $voice.Speak('Please check the microphone. I can hear you clearly now. Wait by the bridge until the path is clear.')
} finally {
    $voice.Dispose()
}
cargo run --locked --release -p onda-core --example pause -- target/phrase.wav |
    Set-Content -Encoding ascii target/pause.csv
if ($LASTEXITCODE) { exit $LASTEXITCODE }
Get-Content target/pause.csv
