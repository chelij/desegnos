$ErrorActionPreference = 'Stop'
Set-Location -LiteralPath $PSScriptRoot
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
$vs = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (-not $vs) { throw 'Visual Studio C++ Build Tools are required.' }
& (Join-Path $vs 'Common7\Tools\Launch-VsDevShell.ps1') -Arch amd64 -HostArch amd64 -SkipAutomaticLocation
$cmakeBin = Join-Path $vs 'Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin'
$env:Path = $cmakeBin + ';' + $env:Path
$env:CMAKE_GENERATOR = 'Visual Studio 17 2022'
$env:CARGO_BUILD_JOBS = '4'
$env:CMAKE_BUILD_PARALLEL_LEVEL = '4'
$env:CARGO_TERM_COLOR = 'never'
& node scripts/prepare-cef.mjs --fetch
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
& node scripts/gpui.mjs build
exit $LASTEXITCODE
