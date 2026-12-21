param(
    [string]$Executable = (Join-Path $PSScriptRoot '../target/release/endfield-panel.exe')
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.IO.Compression.FileSystem

$root = Split-Path -Parent $PSScriptRoot
$dist = Join-Path $root 'dist'
$archive = Join-Path $dist 'EndfieldPanel-win-x64.zip'
$files = [ordered]@{
    'EndfieldPanel.exe' = (Resolve-Path -LiteralPath $Executable).ProviderPath
    'ui/index.html' = Join-Path $root 'ui/index.html'
}
# Select the launchers and guide explicitly so local settings never enter the ZIP.
foreach ($name in @('启动监控.cmd', '停止监控.cmd', '切换至低CPU模式.cmd',
                    '切换至省内存模式.cmd', '使用说明.txt', 'access.example.txt')) {
    $files[$name] = Join-Path $PSScriptRoot "windows/$name"
}
foreach ($image in Get-ChildItem -LiteralPath (Join-Path $root 'ui') -File -Filter '*.webp' | Sort-Object Name) {
    $files["ui/$($image.Name)"] = $image.FullName
}
# HarmonyOS Sans ships unmodified, together with its license agreement.
foreach ($font in Get-ChildItem -LiteralPath (Join-Path $root 'ui') -File -Filter '*.ttf' | Sort-Object Name) {
    $files["ui/$($font.Name)"] = $font.FullName
}
$files['LICENSE_HarmonyOS_Sans.txt'] = Join-Path $root 'LICENSE_HarmonyOS_Sans.txt'

[void][IO.Directory]::CreateDirectory($dist)
$temp = Join-Path $dist ([IO.Path]::GetRandomFileName())
try {
    $zip = [IO.Compression.ZipFile]::Open($temp, 'Create', [Text.Encoding]::UTF8)
    try {
        foreach ($entry in $files.GetEnumerator()) {
            [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
                $zip, $entry.Value, $entry.Key, [IO.Compression.CompressionLevel]::Optimal)
        }
    } finally {
        $zip.Dispose()
    }
    Copy-Item -LiteralPath $temp -Destination $archive -Force
} finally {
    if (Test-Path -LiteralPath $temp) { Remove-Item -LiteralPath $temp }
}
Get-FileHash -LiteralPath $archive -Algorithm SHA256
