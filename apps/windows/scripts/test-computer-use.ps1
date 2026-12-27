# SPDX-License-Identifier: AGPL-3.0-only
# Exercise the actual bundled Windows worker against a disposable interactive window.
param([Parameter(Mandatory=$true)][string]$Binary)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
$root = Join-Path ([System.IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString())
[void][System.IO.Directory]::CreateDirectory($root)
$form = New-Object System.Windows.Forms.Form
$form.Text = "Nola-Control-$([guid]::NewGuid())"
$form.Size = New-Object System.Drawing.Size(600,300)
$form.StartPosition = 'CenterScreen'
$edit = New-Object System.Windows.Forms.TextBox
$edit.AccessibleName = 'NolaFixtureText'
$edit.Dock = 'Top'
$button = New-Object System.Windows.Forms.Button
$button.Text = 'NolaFixtureButton'
$button.Dock = 'Bottom'
$script:clicks = 0
$button.Add_Click({ $script:clicks++ })
$form.Controls.Add($button)
$form.Controls.Add($edit)
$worker = New-Object System.Diagnostics.Process
$worker.StartInfo.FileName = (Resolve-Path -LiteralPath $Binary).Path
$worker.StartInfo.Arguments = '--internal-computer-worker'
$worker.StartInfo.UseShellExecute = $false
$worker.StartInfo.CreateNoWindow = $true
$worker.StartInfo.RedirectStandardInput = $true
$worker.StartInfo.RedirectStandardOutput = $true
$worker.StartInfo.StandardOutputEncoding = [System.Text.Encoding]::UTF8
$started = $false
$script:sequence = 0
function Invoke-DesktopProbe([string]$Action, [hashtable]$Parameters, [bool]$ExpectSuccess=$true) {
    $script:sequence++
    $request = @{req_id=$script:sequence; action="computer_$Action"; args=$Parameters; state_dir=$root}
    $writer.WriteLine(($request | ConvertTo-Json -Compress -Depth 8))
    $pending = $worker.StandardOutput.ReadLineAsync()
    $end = [DateTime]::UtcNow.AddSeconds(20)
    while (!$pending.IsCompleted) {
        [System.Windows.Forms.Application]::DoEvents()
        if ([DateTime]::UtcNow -gt $end) { throw "Worker timed out on $Action" }
        Start-Sleep -Milliseconds 10
    }
    $reply = $pending.GetAwaiter().GetResult() | ConvertFrom-Json
    if ($reply.req_id -ne $script:sequence -or $reply.ok -ne $ExpectSuccess) {
        throw "Unexpected $Action result ($($reply.windows_error))"
    }
    return $reply
}
try {
    $form.Show()
    $form.Activate()
    [System.Windows.Forms.Application]::DoEvents()
    if (!$worker.Start()) { throw 'Worker launch failed' }
    $started = $true
    $writer = [System.IO.StreamWriter]::new($worker.StandardInput.BaseStream, [System.Text.UTF8Encoding]::new($false))
    $writer.AutoFlush = $true
    $status = Invoke-DesktopProbe status @{}
    if (!$status.interactive -or $status.platform -ne 'windows') { throw 'Interactive Windows desktop required' }
    $list = Invoke-DesktopProbe list_displays @{}
    if (!$list.displays.Count) { throw 'No display detected' }
    $target = @{window=$form.Text}
    $null = Invoke-DesktopProbe wait_for_window $target
    $snapshot = Invoke-DesktopProbe accessibility_snapshot $target
    $field = @($snapshot.elements | Where-Object { $_.text -eq 'NolaFixtureText' })
    if ($field.Count -ne 1) { throw 'Expected one accessible edit control' }
    $value = 'Nola ' + [char]0x4f60 + [char]0x597d
    $null = Invoke-DesktopProbe set_element_value @{window=$form.Text; element_id=$field[0].element_id; value=$value}
    if ($edit.Text -ne $value) { throw 'UIA value mismatch' }
    $null = Invoke-DesktopProbe click_element @{window=$form.Text; element_id='stale-id'} $false
    $null = Invoke-DesktopProbe click_element @{window=$form.Text; query='NolaFixtureButton'}
    for ($i=0; $i -lt 25; $i++) {
        [System.Windows.Forms.Application]::DoEvents()
        Start-Sleep -Milliseconds 10
    }
    if ($script:clicks -ne 1) { throw "Expected exactly one click, received $script:clicks" }
    $shot = Invoke-DesktopProbe screenshot_window $target
    $bitmap = [System.Drawing.Image]::FromFile($shot.screenshot_path)
    try {
        if ($bitmap.Width -ne $shot.logical_width -or $bitmap.Height -ne $shot.logical_height) {
            throw 'Screenshot dimensions do not match the reported coordinates'
        }
    } finally { $bitmap.Dispose() }
    $null = Invoke-DesktopProbe open_item @{target='file:///invalid'} $false
    Write-Host 'Windows desktop worker E2E passed'
} finally {
    if ($started -and !$worker.HasExited) { $worker.Kill(); $worker.WaitForExit() }
    $worker.Dispose()
    $form.Dispose()
    [System.IO.Directory]::Delete($root, $true)
}
