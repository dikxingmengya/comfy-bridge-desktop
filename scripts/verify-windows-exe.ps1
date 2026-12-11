# 校验 Windows 可执行文件的 PE Subsystem，并可选检查 WebView2Loader.dll 是否跟随。
# 用法：
#   pwsh -File scripts/verify-windows-exe.ps1 -ExePath <app.exe> -RequireWebView2Loader
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true, Position = 0)]
    [string]$ExePath,

    [switch]$RequireWebView2Loader
)

$ErrorActionPreference = 'Stop'

$resolved = (Resolve-Path -LiteralPath $ExePath).Path
# 一次读入整份文件再按偏移解析：BinaryReader 内部有缓冲，直接改 BaseStream.Position
# 会让后续 Read* 读到旧缓冲区，PE32+ 的 Subsystem 会被误读成 14 之类的值。
$bytes = [System.IO.File]::ReadAllBytes($resolved)
try {
    if ($bytes.Length -lt 0x40) {
        throw "$resolved is not a PE file (too small)"
    }
    if ([System.BitConverter]::ToUInt16($bytes, 0) -ne 0x5A4D) {
        throw "$resolved is not a PE file (missing MZ header)"
    }

    $peOffset = [System.BitConverter]::ToInt32($bytes, 0x3C)
    if ($peOffset -le 0 -or $peOffset + 24 + 70 -gt $bytes.Length) {
        throw "$resolved has an invalid e_lfanew=$peOffset"
    }

    if ([System.BitConverter]::ToUInt32($bytes, $peOffset) -ne 0x00004550) {
        throw "$resolved is not a PE file (missing PE signature)"
    }

    $optionalHeader = $peOffset + 24
    $optionalMagic = [System.BitConverter]::ToUInt16($bytes, $optionalHeader)
    if ($optionalMagic -ne 0x10B -and $optionalMagic -ne 0x20B) {
        throw ("{0} has unsupported optional header magic 0x{1:X}" -f $resolved, $optionalMagic)
    }

    # IMAGE_OPTIONAL_HEADER32/64 的 Subsystem 都在可选头偏移 0x44。
    $subsystem = [System.BitConverter]::ToUInt16($bytes, $optionalHeader + 0x44)
} finally {
    $bytes = $null
}

$kind = if ($optionalMagic -eq 0x20B) { 'PE32+' } else { 'PE32' }
if ($subsystem -ne 2) {
    throw ("{0}: {1} subsystem={2}, expected 2 (IMAGE_SUBSYSTEM_WINDOWS_GUI)" -f $resolved, $kind, $subsystem)
}

$dll = Join-Path (Split-Path -Parent $resolved) 'WebView2Loader.dll'
if ($RequireWebView2Loader -and -not (Test-Path -LiteralPath $dll -PathType Leaf)) {
    throw "${resolved}: WebView2Loader.dll is missing next to the executable"
}

Write-Output ("PASS {0} | {1} | subsystem=2 (Windows GUI) | WebView2Loader={2}" -f `
        $resolved, $kind, $(if (Test-Path -LiteralPath $dll -PathType Leaf) { 'present' } else { 'not checked' }))
