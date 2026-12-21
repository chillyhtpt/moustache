# bench-meeting.ps1
# Runs moustache-cli bench for a set of speech-to-text and post-call set-ups on one
# recorded meeting folder, and writes summary.csv and summary.md.
# Works in Windows PowerShell 5.1 and PowerShell 7. Everything runs on this PC.
# The script makes no network calls and uploads nothing.

param(
    [string]$MeetingDir = "$env:LOCALAPPDATA\com.moustache.desktop\meetings\20",
    [string]$Reference = "$env:USERPROFILE\claude-work\transcript-compare\wispr.txt",
    [string]$Dict = "$env:USERPROFILE\claude-work\transcript-compare\dictionary.txt",
    [string]$Attendees = "Emiel,Noah,Julian,Nick,Andreas",
    [string]$Lang = "nl",
    [string]$OutDir = "$env:USERPROFILE\claude-work\transcript-compare\bench-$(Get-Date -Format 'yyyyMMdd-HHmm')",
    [string]$Cli = ""
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# Terms used for the dictionary file (when -Dict is missing) and for term counting.
$DefaultTerms = @(
    'Splunk', 'lane', 'ATR', 'Empty Tray Detection', 'Emiel',
    'Noah', 'Julian', 'Nick', 'Andreas', 'Frankfurt'
)
$TermsArg = 'Splunk,lane,ATR,Empty Tray Detection,Emiel,Noah,Julian,Nick,Andreas,Frankfurt'

# Read a property from a parsed JSON object. Returns $null when the property is missing.
function Get-Prop($Obj, [string]$Name) {
    if ($null -eq $Obj) { return $null }
    $p = $Obj.PSObject.Properties[$Name]
    if ($null -eq $p) { return $null }
    return $p.Value
}

# Format a number with a fixed number of decimals, or "n/a" when empty.
function Format-Num($Value, [int]$Decimals = 2) {
    if ($null -eq $Value) { return 'n/a' }
    return ([double]$Value).ToString("F$Decimals", [Globalization.CultureInfo]::InvariantCulture)
}

# Convert milliseconds to seconds, or $null.
function To-Seconds($Ms) {
    if ($null -eq $Ms) { return $null }
    return [math]::Round(([double]$Ms) / 1000.0, 2)
}

# Find moustache-cli.exe: explicit path, installed app folders, then PATH.
function Find-Cli([string]$Explicit) {
    if ($Explicit -ne '') {
        if (Test-Path -LiteralPath $Explicit) { return (Resolve-Path -LiteralPath $Explicit).Path }
        throw "CLI not found at -Cli path: $Explicit"
    }
    $candidates = @(
        (Join-Path $env:LOCALAPPDATA 'Programs\Moustache\moustache-cli.exe'),
        (Join-Path $env:ProgramFiles 'Moustache\moustache-cli.exe')
    )
    foreach ($c in $candidates) {
        if (Test-Path -LiteralPath $c) { return $c }
    }
    $cmd = Get-Command 'moustache-cli.exe' -ErrorAction SilentlyContinue
    if ($null -ne $cmd) { return $cmd.Source }
    throw 'moustache-cli.exe not found. Pass -Cli <path>.'
}

# Quote every argument, so paths and terms with spaces reach the CLI intact.
function Join-Args([string[]]$Items) {
    return (($Items | ForEach-Object { '"' + $_ + '"' }) -join ' ')
}

# Check the inputs before any long run starts.
if (-not (Test-Path -LiteralPath $MeetingDir)) { throw "Meeting folder not found: $MeetingDir" }
if (-not (Test-Path -LiteralPath (Join-Path $MeetingDir 'mic.pcm'))) { throw "mic.pcm missing in $MeetingDir" }
if (-not (Test-Path -LiteralPath (Join-Path $MeetingDir 'remote.pcm'))) { throw "remote.pcm missing in $MeetingDir" }
if (-not (Test-Path -LiteralPath $Reference)) { throw "Reference transcript not found: $Reference" }

$CliPath = Find-Cli $Cli
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
Write-Host "CLI:        $CliPath"
Write-Host "Meeting:    $MeetingDir"
Write-Host "Reference:  $Reference"
Write-Host "Output:     $OutDir"

# Use the dictionary file when it exists. Otherwise write one next to the output.
if (Test-Path -LiteralPath $Dict) {
    $DictPath = (Resolve-Path -LiteralPath $Dict).Path
    Write-Host "Dictionary: $DictPath"
} else {
    $DictPath = Join-Path $OutDir 'dictionary.txt'
    Set-Content -LiteralPath $DictPath -Value $DefaultTerms -Encoding UTF8
    Write-Host "Dictionary missing. Wrote default terms to: $DictPath"
}

# The set-ups, run in this order. Diarize only runs in set-ups 1 and 5.
$Setups = @(
    @{ Name = '1-parakeet';                    Args = @('--stt', 'parakeet', '--diarize') },
    @{ Name = '2-parakeet-dict';               Args = @('--stt', 'parakeet', '--dictionary-pass') },
    @{ Name = '3-parakeet-hotwords-dict';      Args = @('--stt', 'parakeet-hotwords', '--dictionary-pass') },
    @{ Name = '4-whisper-dict';                Args = @('--stt', 'whisper', '--dictionary-pass') },
    @{ Name = '5-parakeet-redecode-dict-diar'; Args = @('--stt', 'parakeet', '--redecode', '--dictionary-pass', '--diarize') },
    @{ Name = '6-redecode-dict-llm-fast';      Args = @('--stt', 'parakeet', '--redecode', '--dictionary-pass', '--llm', 'fast') },
    @{ Name = '7-redecode-dict-llm-balanced';  Args = @('--stt', 'parakeet', '--redecode', '--dictionary-pass', '--llm', 'balanced') },
    @{ Name = '8-redecode-dict-llm-deep';      Args = @('--stt', 'parakeet', '--redecode', '--dictionary-pass', '--llm', 'deep') }
)

$Rows = New-Object System.Collections.Generic.List[object]

foreach ($s in $Setups) {
    $name = $s.Name
    $jsonPath = Join-Path $OutDir "$name.json"
    $mdPath = Join-Path $OutDir "$name.transcript.md"
    $errPath = Join-Path $OutDir "$name.stderr.log"
    $outPath = Join-Path $OutDir "$name.stdout.log"

    $cliArgs = @('bench', '--dir', $MeetingDir, '--reference', $Reference, '--dict', $DictPath,
                 '--terms', $TermsArg, '--attendees', $Attendees, '--lang', $Lang,
                 '--out', $jsonPath, '--transcript-out', $mdPath) + $s.Args

    Write-Host ''
    Write-Host "== $name : $($s.Args -join ' ')"

    $status = 'ok'
    $note = ''
    $wall = $null
    $result = $null
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    try {
        $p = Start-Process -FilePath $CliPath -ArgumentList (Join-Args $cliArgs) -Wait -PassThru `
            -RedirectStandardError $errPath -RedirectStandardOutput $outPath
        $sw.Stop()
        $wall = [math]::Round($sw.Elapsed.TotalSeconds, 1)
        if ($p.ExitCode -ne 0) {
            $errText = ''
            if (Test-Path -LiteralPath $errPath) { $errText = (Get-Content -LiteralPath $errPath -Raw) }
            if ($errText -match 'not installed') {
                $status = 'skipped'
                $note = ('model not installed: ' + (($errText -split "`r?`n" | Where-Object { $_ -match 'not installed' }) | Select-Object -First 1).Trim())
                Write-Host "SKIPPED: $note" -ForegroundColor Yellow
            } else {
                $status = 'failed'
                $note = "exit code $($p.ExitCode). See $errPath"
                Write-Host "FAILED: $note" -ForegroundColor Red
            }
        } elseif (Test-Path -LiteralPath $jsonPath) {
            $result = Get-Content -LiteralPath $jsonPath -Raw | ConvertFrom-Json
            Write-Host "OK: wall $wall s"
        } else {
            $status = 'failed'
            $note = "no JSON written. See $errPath"
            Write-Host "FAILED: $note" -ForegroundColor Red
        }
    } catch {
        # Keep going with the next set-up when one set-up fails.
        if ($sw.IsRunning) { $sw.Stop() }
        $wall = [math]::Round($sw.Elapsed.TotalSeconds, 1)
        $status = 'failed'
        $note = $_.Exception.Message
        Write-Host "FAILED: $note" -ForegroundColor Red
    }

    $models = ''
    $llmRejected = $null; $llmLoops = $null; $llmAccepted = $null; $redecoded = $null
    $row = [ordered]@{
        setup = $name
        status = $status
        models = ''
        wall_s = $wall
        live_stt_s = $null
        diarize_s = $null
        postcall_s = $null
        stop_to_transcript_s = $null
        wer = $null
        term_errors = $null
        language_switches = $null
        llm_chunks_rejected = $null
        llm_loops = $null
        llm_accepted = $null
        redecoded = $null
        note = $note
    }

    if ($null -ne $result) {
        $modelParts = @()
        foreach ($m in @(Get-Prop $result 'models')) {
            $mb = [math]::Round(([double](Get-Prop $m 'bytes_on_disk')) / 1MB, 0)
            $modelParts += ("{0} ({1} MB)" -f (Get-Prop $m 'id'), $mb)
        }
        $pc = Get-Prop $result 'postcall'
        $switches = @(Get-Prop $result 'language_switches')
        $row.models = ($modelParts -join '; ')
        $row.live_stt_s = To-Seconds (Get-Prop $result 'live_stt_ms')
        $row.diarize_s = To-Seconds (Get-Prop $result 'diarize_ms')
        $row.postcall_s = To-Seconds (Get-Prop $pc 'total_ms')
        $row.stop_to_transcript_s = To-Seconds (Get-Prop $result 'stop_to_transcript_ms')
        $row.wer = [math]::Round([double](Get-Prop $result 'wer_vs_reference'), 4)
        $row.term_errors = Get-Prop $result 'term_errors'
        $row.language_switches = $switches.Count
        $row.llm_chunks_rejected = Get-Prop $pc 'llm_chunks_rejected'
        $row.llm_loops = Get-Prop $pc 'llm_loops'
        $row.llm_accepted = Get-Prop $pc 'llm_accepted'
        $row.redecoded = Get-Prop $pc 'redecoded'
    }
    $Rows.Add([pscustomobject]$row)
}

# Write summary.csv
$csvPath = Join-Path $OutDir 'summary.csv'
$Rows | Export-Csv -LiteralPath $csvPath -NoTypeInformation -Encoding UTF8

# Write summary.md
$mdLines = New-Object System.Collections.Generic.List[string]
$mdLines.Add('# Benchmark summary')
$mdLines.Add('')
$mdLines.Add("Meeting folder: $MeetingDir  ")
$mdLines.Add("Reference: $Reference  ")
$mdLines.Add("Language: $Lang  ")
$mdLines.Add('')
$mdLines.Add('| setup | status | models | wall s | live STT s | diarize s | post-call s | stop-to-transcript s | WER | term errors | language switches | LLM chunks rejected | LLM loops | LLM accepted | redecoded | note |')
$mdLines.Add('|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|')
foreach ($r in $Rows) {
    $cells = @(
        $r.setup, $r.status, $r.models,
        (Format-Num $r.wall_s 1), (Format-Num $r.live_stt_s 1), (Format-Num $r.diarize_s 1),
        (Format-Num $r.postcall_s 1), (Format-Num $r.stop_to_transcript_s 1),
        (Format-Num $r.wer 4), (Format-Num $r.term_errors 0), (Format-Num $r.language_switches 0),
        (Format-Num $r.llm_chunks_rejected 0), (Format-Num $r.llm_loops 0), (Format-Num $r.llm_accepted 0),
        (Format-Num $r.redecoded 0), ($r.note -replace '\|', '/')
    )
    $mdLines.Add('| ' + ($cells -join ' | ') + ' |')
}
$mdLines.Add('')
$mdLines.Add('Per-run files: <setup>.json (result), <setup>.transcript.md (transcript), <setup>.stderr.log.')
Set-Content -LiteralPath (Join-Path $OutDir 'summary.md') -Value $mdLines -Encoding UTF8

Write-Host ''
Write-Host 'Done. Files:' -ForegroundColor Green
Write-Host "  $csvPath"
Write-Host "  $(Join-Path $OutDir 'summary.md')"
Write-Host "  $OutDir"

# Copy the output folder path to the clipboard, so the user can paste it.
try {
    Set-Clipboard -Value $OutDir
    Write-Host 'The output folder path is on the clipboard.'
} catch {
    Write-Host "Could not copy to clipboard: $($_.Exception.Message)" -ForegroundColor Yellow
}
