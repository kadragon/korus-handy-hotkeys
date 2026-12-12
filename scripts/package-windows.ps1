param(
    [Parameter(Mandatory)][string]$Version,
    [Parameter(Mandatory)][string]$Executable,
    [Parameter(Mandatory)][string]$OutputDirectory,
    [string]$MakeNsis = 'makensis.exe'
)

$ErrorActionPreference = 'Stop'
if ($Version -notmatch '^(0|[1-9][0-9]{0,4})\.(0|[1-9][0-9]{0,4})\.(0|[1-9][0-9]{0,4})$' -or
    @($Version.Split('.') | Where-Object { [int]$_ -gt 65535 }).Count -ne 0) {
    throw 'Expected a stable version with three Windows version components.'
}
$source = (Resolve-Path -LiteralPath $Executable).Path
$directory = New-Item -ItemType Directory -Path $OutputDirectory -Force
$installer = Join-Path $directory.FullName 'KorusHandyHotkeys-Setup-x64.exe'
$script = Join-Path $PSScriptRoot '..\installer\handy-hotkeys.nsi'
& $MakeNsis /WX /NOCD "/DVERSION=$Version" "/DINPUT_EXE=$source" "/DPACKAGE=$installer" $script
if ($LASTEXITCODE -ne 0 -or !(Test-Path -LiteralPath $installer -PathType Leaf)) {
    throw 'Windows installer compilation failed.'
}
