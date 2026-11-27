# HTTP load test: Chyabrung (:3001) vs Axum (:3002) with oha.
# Requires: cargo install oha
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")
cargo build --release -p chyabrung-benches --bin bench-servers
$server = Start-Process -FilePath ".\target\release\bench-servers.exe" -PassThru -WindowStyle Hidden
try {
    Start-Sleep -Seconds 1
    $duration = if ($env:DURATION) { $env:DURATION } else { "10s" }
    $conns = if ($env:CONNS) { $env:CONNS } else { "128" }
    foreach ($path in @("/", "/json", "/users/42")) {
        foreach ($port in @(3001, 3002)) {
            $name = if ($port -eq 3001) { "chyabrung" } else { "axum" }
            Write-Host "== $name $path =="
            oha -z $duration -c $conns --no-tui "http://127.0.0.1:$port$path" | Select-String "Requests/sec|Average|99.00%"
        }
    }
}
finally {
    Stop-Process -Id $server.Id
}
