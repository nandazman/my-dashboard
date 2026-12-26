# Builds and restarts the dashboard app. Ends every session the app runs.
# Run it from a terminal that is NOT one of those sessions.
$root = $PSScriptRoot
foreach ($name in 'agent-dashboard-app', 'agent-dashboard-rs') {
  Get-Process $name -ErrorAction SilentlyContinue | Stop-Process -Force
}
Start-Sleep -Seconds 2
Get-ChildItem "$root\target\release\*.old.exe", "$root\app\target\release\*.old.exe" -ErrorAction SilentlyContinue |
  Remove-Item -ErrorAction SilentlyContinue
# Build after the stop: Windows cannot overwrite a running exe.
foreach ($manifest in "$root\Cargo.toml", "$root\app\Cargo.toml") {
  cargo build --release --manifest-path $manifest
  if ($LASTEXITCODE -ne 0) { Write-Warning "Build failed: $manifest. Starting what is already built." }
}
Start-Process "$root\app\target\release\agent-dashboard-app.exe"
