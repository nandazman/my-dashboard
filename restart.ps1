# Restarts the dashboard app. Ends every session the app runs.
# Run it from a terminal that is NOT one of those sessions.
$root = $PSScriptRoot
foreach ($name in 'agent-dashboard-app', 'agent-dashboard-rs') {
  Get-Process $name -ErrorAction SilentlyContinue | Stop-Process -Force
}
Start-Sleep -Seconds 2
Get-ChildItem "$root\target\release\*.old.exe", "$root\app\target\release\*.old.exe" -ErrorAction SilentlyContinue |
  Remove-Item -ErrorAction SilentlyContinue
Start-Process "$root\app\target\release\agent-dashboard-app.exe"
