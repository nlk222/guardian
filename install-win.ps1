$ErrorActionPreference = 'Continue'
$dir = 'C:\ProgramData\guardian'
$cfg = 'C:\ProgramData\guardian\guardian.ini'
New-Item -ItemType Directory -Force -Path $dir | Out-Null
New-Item -ItemType Directory -Force -Path "$dir\snapshots" | Out-Null

$action = New-ScheduledTaskAction -Execute "$dir\guardian.exe" -Argument "-c `"$cfg`"" -WorkingDirectory $dir
$trigger = New-ScheduledTaskTrigger -AtStartup
$settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -StartWhenAvailable -RestartCount 999 -RestartInterval (New-TimeSpan -Minutes 1) -ExecutionTimeLimit ([TimeSpan]::Zero) -MultipleInstances IgnoreNew
$principal = New-ScheduledTaskPrincipal -UserId 'SYSTEM' -LogonType ServiceAccount -RunLevel Highest

if (Get-ScheduledTask -TaskName 'Guardian' -ErrorAction SilentlyContinue) {
    Unregister-ScheduledTask -TaskName 'Guardian' -Confirm:$false
}
Register-ScheduledTask -TaskName 'Guardian' -Action $action -Trigger $trigger -Settings $settings -Principal $principal | Out-Null
Write-Output 'task registered'
Start-ScheduledTask -TaskName 'Guardian'
Start-Sleep -Seconds 6
Get-Process guardian -ErrorAction SilentlyContinue | Select-Object Id, @{n='WS_MB';e={[int]($_.WorkingSet64/1MB)}} | Format-Table -AutoSize | Out-String
if (Test-Path "$dir\guardian.log") { Get-Content "$dir\guardian.log" -Tail 5 }
