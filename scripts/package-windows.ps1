$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')
cargo build --locked --profile dist -p wise-desktop
if ($LASTEXITCODE -ne 0) { throw 'Cargo build failed' }
$bundle = 'dist/wise-0.3.0-windows'
if (Test-Path $bundle) { throw 'Bundle already exists' }
New-Item -ItemType Directory -Path $bundle | Out-Null
Copy-Item target/dist/wise.exe, README.md, LICENSE, NOTICE, THIRD_PARTY_NOTICES.md $bundle
Copy-Item dependency-licenses, docs -Destination $bundle -Recurse
Compress-Archive -Path "$bundle/*" -DestinationPath "$bundle.zip"
Write-Output "Created $bundle.zip (unsigned)."
