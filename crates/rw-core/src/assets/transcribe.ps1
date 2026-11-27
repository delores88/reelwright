# Input is an engine-created PCM file. No project text is interpolated into
# PowerShell and the recognizer never opens a microphone.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
try {
    Add-Type -AssemblyName System.Speech
    $model = [System.Speech.Recognition.SpeechRecognitionEngine]::InstalledRecognizers() |
        Where-Object { $_.Culture.Name -eq 'en-US' } | Select-Object -First 1
    if (!$model) { throw 'Install English (United States) desktop speech recognition to transcribe this asset.' }
    if ($env:RW_ASSET_SPEECH_MODE -eq 'identity') {
        [Console]::WriteLine((@{ id = $model.Id; version = $model.AdditionalInfo['Version']; assembly = $model.GetType().Assembly.FullName } | ConvertTo-Json -Compress))
        exit 0
    }

    $engine = [System.Speech.Recognition.SpeechRecognitionEngine]::new($model)
    try {
        $engine.LoadGrammar([System.Speech.Recognition.DictationGrammar]::new())
        $engine.SetInputToWaveFile($env:RW_ASSET_WAV)
        $engine.InitialSilenceTimeout = [TimeSpan]::Zero
        $engine.BabbleTimeout = [TimeSpan]::Zero
        Register-ObjectEvent $engine SpeechRecognized -SourceIdentifier rw.words
        Register-ObjectEvent $engine RecognizeCompleted -SourceIdentifier rw.done
        $engine.RecognizeAsync([System.Speech.Recognition.RecognizeMode]::Multiple)
        $words = [Collections.Generic.List[object]]::new()
        while ($true) {
            $event = Wait-Event
            try {
                $details = $event.SourceEventArgs
                if ($event.SourceIdentifier -eq 'rw.done') {
                    if ($details.Error) { throw $details.Error }
                    if ($details.Cancelled -or $details.InitialSilenceTimeout -or $details.BabbleTimeout) {
                        throw 'Speech recognition was interrupted before the end of the file.'
                    }
                    break
                }
                if ($event.SourceIdentifier -ne 'rw.words') { continue }
                $result = $details.Result
                foreach ($word in $result.Words) {
                    $text = $word.Text
                    if ([string]::IsNullOrWhiteSpace($text)) { $text = $word.LexicalForm }
                    $fragment = $result.GetAudioForWordRange($word, $word)
                    # GetAudioForWordRange reports the word offset within the phrase.
                    $position = $result.Audio.AudioPosition + $fragment.AudioPosition
                    $words.Add(@{
                        text = $text
                        start_ms = [long][Math]::Round($position.TotalMilliseconds)
                        end_ms = [long][Math]::Round(($position + $fragment.Duration).TotalMilliseconds)
                    })
                }
            } finally { Remove-Event -EventIdentifier $event.EventIdentifier }
        }
        [Console]::WriteLine((@{ words = $words.ToArray() } | ConvertTo-Json -Depth 4 -Compress))
    } finally {
        Unregister-Event -SourceIdentifier rw.words -ErrorAction SilentlyContinue
        Unregister-Event -SourceIdentifier rw.done -ErrorAction SilentlyContinue
        $engine.Dispose()
    }
} catch {
    [Console]::Error.WriteLine($_.Exception.Message)
    exit 1
}
