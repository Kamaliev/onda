#!/bin/sh
# Local macOS synthetic speech for repeatable lab measurements.
set -eu
dest=$(mktemp -d "${TMPDIR:-/tmp}/rustcuster-voices.XXXXXX")
speak() {
    say -v "$1" -o "$dest/$2.aiff" "$3"
    afconvert -f WAVE -d LEI16@16000 -c 1 "$dest/$2.aiff" "$dest/$2.wav"
}
for v in Samantha Daniel Fred Kathy; do
    speak "$v" "$v-ref" 'When I join a call, I want my friends to hear my voice clearly. A conversation starts with a few short sentences, and continues as we play the game together.'
done
speak Samantha Samantha 'Please move to the left, check the top floor, and tell me when the path is clear. I will be waiting near the bridge.'
speak Daniel Daniel 'Tomorrow the weather should be nice enough for a trip to the lake. Would you bring your camera along?'
speak Fred Fred 'I have a meeting this afternoon. Let me grab my headphones before we start the discussion.'
speak Kathy Kathy 'Can you hear me from the back of the room? We need to check the microphone before the next conference.'
speak Milena Milena-ref 'Когда я подключаюсь к звонку, я хочу, чтобы друзья хорошо меня слышали. Мы общаемся, играем и обсуждаем планы на вечер.'
speak Milena Milena 'Подожди у моста, я проверю верхний этаж и скажу, когда можно будет идти дальше.'
printf '%s\n' "$dest"
