# Windows UI tests: drives the published Loom.exe with the WinApp CLI (winapp ui ...), in a light and a dark run, on a
# scratch database in %TEMP% seeded through the loom command. Every screen gets a screenshot in -Out.
# Adapted from OpenBoard's windows/tests/ui/run.ps1 (MIT). See THIRD_PARTY_NOTICES.md.
param(
    [Parameter(Mandatory)] [string] $App,
    [Parameter(Mandatory)] [string] $Out,
    [Parameter(Mandatory)] [string] $Loom,
    [Parameter(Mandatory)] [string] $Config,
    [string] $WinApp
)
$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Force -Path $Out | Out-Null
$winappCli = if ($WinApp) {
    (Resolve-Path -LiteralPath $WinApp -ErrorAction Stop).Path
} else {
    (Get-Command winapp -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source
}
$exe = Join-Path $App 'Loom.exe'
foreach ($file in $exe, $Loom, $Config) {
    if (-not (Test-Path -LiteralPath $file -PathType Leaf)) { throw "Missing file: $file" }
}
$script:failures = @()
$script:shot = 0

Add-Type -Namespace LoomTests -Name Window -MemberDefinition @'
    [System.Runtime.InteropServices.DllImport("user32.dll")]
    public static extern bool ShowWindowAsync(System.IntPtr window, int command);
'@

function Invoke-WinApp {
    $ErrorActionPreference = 'Continue'
    $output = & $winappCli @args 2>&1 | Out-String
    if ($LASTEXITCODE -ne 0) { throw "winapp $($args -join ' ') failed:`n$output" }
    return $output
}

function Ui([string] $verb) { Invoke-WinApp ui $verb @args --app $script:appId }
function Wait([string] $selector, [int] $timeout = 15000) { Ui wait-for $selector --timeout $timeout | Out-Null }
function WaitText([string] $text, [int] $timeout = 15000) { Ui wait-for $text --type Text --timeout $timeout | Out-Null }
function Gone([string] $selector, [int] $timeout = 15000) { Ui wait-for $selector --gone --timeout $timeout | Out-Null }
function Click([string] $selector) { Ui click $selector | Out-Null }
function Invoke-Ui([string] $selector) { Ui invoke $selector @args | Out-Null }
function Keys([string] $keys) { Ui focus | Out-Null; Ui send-keys $keys --via send-input | Out-Null; Start-Sleep -Milliseconds 400 }
function Set-UiValue([string] $selector, [string] $text) { Ui set-value $selector $text | Out-Null }

function Shot([string] $name) {
    $script:shot++
    $file = Join-Path $Out ('{0}-{1:d2}-{2}.png' -f $script:theme, $script:shot, $name)
    Start-Sleep -Milliseconds 700
    if ($script:window) {
        Ui screenshot --window $script:window --capture-screen --output $file | Out-Null
    } else {
        Ui screenshot --output $file | Out-Null
    }
}

# The loom command on the scratch database, never the runner's own setup.
function Loom {
    $env:LOOM_DB = $script:db
    $env:LOOM_CONFIG = $script:themeConfig
    $env:LOOM_OWNER_PROOF = 'off'
    try {
        $output = & $Loom @args --json 2>&1 | Out-String
        if ($LASTEXITCODE -ne 0) { throw "loom $($args -join ' ') failed:`n$output" }
        return $output | ConvertFrom-Json
    } finally {
        Remove-Item Env:LOOM_DB, Env:LOOM_CONFIG -ErrorAction SilentlyContinue
    }
}

function Step([string] $name, [scriptblock] $body) {
    try {
        & $body
        Write-Host "PASS $script:theme $name"
    } catch {
        Write-Host "FAIL $script:theme $name`n$($_.Exception.Message)"
        $script:failures += "$script:theme $name"
        $log = Join-Path (Split-Path $script:db) 'app.log'
        if (Test-Path $log) { Write-Host '--- app.log ---'; Get-Content $log -Tail 30 | Write-Host }
        try { Ui screenshot --output (Join-Path $Out ('{0}-fail-{1}.png' -f $script:theme, ($name -replace '\W', '-'))) | Out-Null } catch { }
        try { Keys 'esc' } catch { }
    }
}

foreach ($theme in @('light', 'dark')) {
    $script:theme = $theme
    $script:shot = 0
    $folder = Join-Path $env:TEMP "loom-ui-$theme-$([Guid]::NewGuid().ToString('N'))"
    New-Item -ItemType Directory -Force -Path $folder | Out-Null
    # Not $script:config: PowerShell names ignore case, so that would overwrite -Config.
    $script:themeConfig = Join-Path $folder 'loom.toml'
    Copy-Item -LiteralPath $Config -Destination $script:themeConfig
    $script:db = Join-Path $folder 'loom.db'

    # Seed: two items planned for now, one started (in progress), and a decision for the owner.
    $notes = Loom work new 'Write the release notes' --repo app --type docs --horizon now
    $login = Loom work new 'Fix the sign-in page' --repo app --type bug --horizon now
    $script:notes = $notes.work.id
    $script:login = $login.work.id
    $decision = Loom decide ask 'Release plan for the example app (from the UI test)' 'Ship the release notes today?' `
        'The release waits on this answer' --situation 'The notes are written and reviewed' `
        --option 'Ship' --does 'Publishes the notes today' --option 'Wait' --does 'Holds them until tomorrow' --work $script:notes
    $script:decision = $decision.id
    Write-Host "seeded $script:notes, $script:login and $script:decision"

    $process = Start-Process -FilePath $exe -ArgumentList @('--config', "`"$script:themeConfig`"", '--db', "`"$script:db`"", '--theme', $theme) -PassThru
    $script:appId = "$($process.Id)"
    $script:window = $null

    try {
        Wait 'today-page' 60000
        $process.Refresh()
        if ($process.MainWindowHandle -ne [IntPtr]::Zero) {
            $script:window = $process.MainWindowHandle.ToInt64().ToString()
            [LoomTests.Window]::ShowWindowAsync($process.MainWindowHandle, 3) | Out-Null
        }
        Write-Host "PASS $theme launch opens Today on the --db database"
    } catch {
        $log = Join-Path $folder 'app.log'
        if (Test-Path $log) { Get-Content $log -Tail 30 | Write-Host }
        try { Ui screenshot --output (Join-Path $Out "$theme-fail-launch.png") | Out-Null } catch { }
        Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
        throw
    }

    Step 'today shows the decision in full and answers it' {
        Wait 'needs-you'
        Wait "decision-$script:decision"
        WaitText 'Ship the release notes today?'
        WaitText 'Holds them until tomorrow'
        Wait "row-$script:notes"
        Shot 'today'
        Invoke-Ui "answer-$script:decision-1"
        Gone "decision-$script:decision"
        $open = @(Loom decide list)
        if ($open | Where-Object { $_.id -eq $script:decision }) { throw "$script:decision is still open after Wait" }
        Shot 'today-answered'
    }

    Step 'agent board lists the items by stage' {
        Keys 'ctrl+3'
        Wait 'agent-board'
        Wait 'lane-now'
        Wait "card-$script:login"
        Shot 'agent-board'
        Invoke-Ui 'layout-list'
        Wait 'board-list'
        Shot 'agent-list'
        Invoke-Ui 'layout-board'
        Wait 'board'
    }

    Step 'item panel: details and history' {
        Invoke-Ui "card-$script:notes"
        Wait 'item-panel'
        WaitText 'Write the release notes'
        Shot 'item-panel'
        Invoke-Ui 'panel-tab-history'
        Shot 'item-history'
        Invoke-Ui 'panel-tab-details'
    }

    Step 'item thread: a message about the item' {
        Invoke-Ui 'panel-tab-thread'
        Wait 'panel-thread'
        Set-UiValue 'thread-reply' 'Notes are ready for review'
        Invoke-Ui 'thread-send'
        WaitText 'Notes are ready for review'
        Shot 'item-thread'
        Invoke-Ui 'panel-tab-details'
        Invoke-Ui 'panel-close'
    }

    Step 'shared board opens (kanban and list)' {
        Keys 'ctrl+2'
        Wait 'shared-board'
        Shot 'shared-board'
        Invoke-Ui 'layout-list'
        Shot 'shared-list'
        Invoke-Ui 'layout-board'
    }

    Step 'room: post, open the thread, reply' {
        Click 'nav-room'
        Wait 'room-page'
        Wait 'room-compose'
        Set-UiValue 'room-compose' 'Standup moves to ten'
        Invoke-Ui 'room-send'
        WaitText 'Standup moves to ten'
        Shot 'room'
        Invoke-Ui 'Reply or see receipts' --type Button
        Wait 'room-thread'
        Set-UiValue 'thread-reply-room' 'Ten works for me'
        Invoke-Ui 'thread-reply-send'
        WaitText 'Ten works for me'
        Shot 'room-thread'
        Invoke-Ui 'thread-close'
    }

    Step 'search palette' {
        Keys 'ctrl+k'
        Wait 'search-field'
        Set-UiValue 'search-field' 'release'
        Start-Sleep -Milliseconds 500
        Shot 'search-palette'
        Keys 'esc'
        Gone 'search-field'
    }

    Step 'menu bar and filters' {
        Click 'menu-item'
        Start-Sleep -Milliseconds 500
        Shot 'menu-item'
        Keys 'esc'
        Keys 'ctrl+3'
        Invoke-Ui 'filter-menu'
        Start-Sleep -Milliseconds 500
        Shot 'filter-menu'
        Keys 'esc'
    }

    foreach ($page in 'overview', 'modules', 'labels', 'archive', 'decisions', 'runs', 'roadmap', 'insights', 'releases', 'reviews', 'learning', 'docs', 'search', 'settings') {
        Step "page $page" {
            Click "nav-$page"
            Wait "$page-page"
            Start-Sleep -Milliseconds 800
            Shot $page
        }
    }

    Step 'settings: GitHub and updates' {
        Click 'nav-settings'
        Invoke-Ui 'settings-tab-github'
        Wait 'github-settings'
        Shot 'settings-github'
        Invoke-Ui 'settings-tab-updates'
        Wait 'settings-updates'
        Shot 'settings-updates'
        Invoke-Ui 'settings-tab-about'
        Wait 'settings-about'
        Shot 'settings-about'
    }

    Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
    Start-Sleep -Seconds 1
}

if ($script:failures.Count -gt 0) {
    Write-Host "`n$($script:failures.Count) step(s) failed:`n  $($script:failures -join "`n  ")"
    exit 1
}
Write-Host "`nAll UI steps passed."
