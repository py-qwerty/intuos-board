# Compila Pizarra en modo release y la empaqueta para Windows:
#   dist\Pizarra-windows\pizarra.exe + LEEME.txt   y   dist\Pizarra-windows.zip
#
# Uso (PowerShell, desde cualquier carpeta del repositorio):
#   .\scripts\bundle-pizarra.ps1               # compila y empaqueta
#   .\scripts\bundle-pizarra.ps1 -SinCompilar  # solo empaqueta lo ya compilado
#
# Si PowerShell no deja ejecutar scripts:
#   powershell -ExecutionPolicy Bypass -File .\scripts\bundle-pizarra.ps1
#
# (Este archivo va sin tildes a proposito: Windows PowerShell 5 lee mal los
#  scripts en UTF-8 sin marca BOM.)
param([switch]$SinCompilar)

$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')

if (-not $SinCompilar) {
    cargo build --release -p pizarra
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}

$exe = 'target\release\pizarra.exe'
if (-not (Test-Path $exe)) {
    Write-Error "No existe $exe. Compila antes: cargo build --release -p pizarra"
}

$dist = 'dist\Pizarra-windows'
if (Test-Path $dist) { Remove-Item -Recurse -Force $dist }
New-Item -ItemType Directory -Force $dist | Out-Null
Copy-Item $exe $dist
Copy-Item 'scripts\LEEME-windows.txt' (Join-Path $dist 'LEEME.txt')

$zip = 'dist\Pizarra-windows.zip'
Compress-Archive -Path (Join-Path $dist '*') -DestinationPath $zip -Force
Write-Host "Listo: $dist  y  $zip"
