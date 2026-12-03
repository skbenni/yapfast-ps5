param(
    [Parameter(Mandatory = $true)]
    [string]$Ps5Host,
    [string]$Elf = "target\x86_64-sie-ps5-std\release\yapvoice-daemon",
    [int]$Port = 9021,
    [int]$TimeoutMs = 10000
)

$ErrorActionPreference = "Stop"

if (-not (Test-Path -LiteralPath $Elf)) {
    throw "ELF not found: $Elf (run scripts/build-daemon.sh first)"
}

$payload = [System.IO.File]::ReadAllBytes((Resolve-Path -LiteralPath $Elf).Path)
Write-Host "Uploading $($payload.Length) bytes to $Ps5Host`:$Port ..."

$client = [System.Net.Sockets.TcpClient]::new()
$connect = $client.BeginConnect($Ps5Host, $Port, $null, $null)
if (-not $connect.AsyncWaitHandle.WaitOne($TimeoutMs)) {
    $client.Close()
    throw "Connect to $Ps5Host`:$Port timed out. Is an ELF loader running?"
}
$client.EndConnect($connect)

$stream = $client.GetStream()
$stream.WriteTimeout = $TimeoutMs
$stream.Write($payload, 0, $payload.Length)
$stream.Flush()
$client.Close()

Write-Host "Payload sent. Watch the PS5 for the 'Yapfast voice' toast."
Write-Host "Then start the Media app; it reconnects to 127.0.0.1:17777."
