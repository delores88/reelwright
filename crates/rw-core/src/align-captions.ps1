# Only the embedded, static script is passed to Windows PowerShell. All
# project text and filenames are data in a private UTF-8 JSON request.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
try {
    Add-Type -AssemblyName System.Speech
    $request = [IO.File]::ReadAllText($env:RW_CAPTIONS_REQUEST) | ConvertFrom-Json
    $installed = [System.Speech.Recognition.SpeechRecognitionEngine]::InstalledRecognizers()
    $model = $installed | Where-Object { $_.Culture.Name -eq 'en-US' } | Select-Object -First 1
    if (!$model) { throw 'English (United States) Windows desktop speech recognition is required for captions.' }
    $engine = [System.Speech.Recognition.SpeechRecognitionEngine]::new($model)
    try {
        $lines = @(foreach ($line in $request.lines) {
            $engine.UnloadAllGrammars()
            $grammar = [System.Speech.Recognition.GrammarBuilder]::new()
            $grammar.Culture = $model.Culture
            $count = 0
            foreach ($group in $line.groups) {
                foreach ($token in $group.lexical) {
                    $grammar.Append($token)
                    $count++
                }
            }
            $engine.LoadGrammar([System.Speech.Recognition.Grammar]::new($grammar))
            $engine.SetInputToWaveFile($line.wav)
            $result = $engine.Recognize([TimeSpan]::FromSeconds(10))
            if (!$result -or !$result.Audio -or $result.Confidence -lt 0.35 -or $result.Words.Count -ne $count) {
                throw "Could not align every word of scene $($line.scene), sentence $($line.number), to its recorded narration."
            }
            $index = 0
            $words = @(foreach ($group in $line.groups) {
                $first = $result.Words[$index]
                foreach ($token in $group.lexical) {
                    if ($result.Words[$index].LexicalForm -ine $token) {
                        throw "Unexpected recognized word in scene $($line.scene), sentence $($line.number)."
                    }
                    $index++
                }
                $last = $result.Words[($index - 1)]
                $audio = $result.GetAudioForWordRange($first, $last)
                $start = [long][Math]::Round(($result.Audio.AudioPosition + $audio.AudioPosition).TotalMilliseconds)
                $end = $start + [long][Math]::Round($audio.Duration.TotalMilliseconds)
                @{ text = $group.text; start_ms = $start; end_ms = $end }
            })
            @{ words = $words }
            $engine.SetInputToNull()
        })
        [Console]::WriteLine((@{ model = $model.Id; lines = $lines } | ConvertTo-Json -Depth 6 -Compress))
    } finally {
        $engine.Dispose()
    }
} catch {
    [Console]::Error.WriteLine($_.Exception.Message)
    exit 1
}
