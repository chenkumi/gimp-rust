# 把原始碼打包成 zip,只含 git 追蹤與「未追蹤但未被 .gitignore 忽略」的檔案
# (target/、bench-*.txt 等可重建產物由 .gitignore 排除)。
# 用法:
#   .\scripts\pack-source.ps1                     # 輸出到 repo 上一層的 gimp-rust-src.zip
#   .\scripts\pack-source.ps1 -Output C:\x.zip
#   .\scripts\pack-source.ps1 -HeadOnly           # 只打包最新提交(忽略工作目錄修改)
param(
    [string]$Output,
    [switch]$HeadOnly
)
# 預設會排除 Claude Code 的 session 匯出(YYYY-MM-DD-*.txt,可能含對話內容),見下方 $excluded。

$ErrorActionPreference = 'Stop'
$root = (git -C $PSScriptRoot rev-parse --show-toplevel).Trim()
if (-not $Output) { $Output = Join-Path (Split-Path $root -Parent) 'gimp-rust-src.zip' }
$Output = [IO.Path]::GetFullPath($Output)
$prefix = (Split-Path $root -Leaf)

# 輸出只能是新的 .zip 路徑或既有的 .zip;絕不覆蓋其他檔案,也不把萬用字元當樣式。
if ([IO.Path]::GetExtension($Output) -ne '.zip') { throw "Output must end in .zip: $Output" }
if ((Test-Path -LiteralPath $Output -PathType Container)) { throw "Output is a directory: $Output" }
# 先寫到暫存檔,成功後才取代目標,失敗時舊的 zip 還在。
$tmp = "$Output.tmp"
if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Force }
$excluded = @('20??-??-??-*.txt')  # 只比對檔名

if ($HeadOnly) {
    git -C $root archive --format=zip "--prefix=$prefix/" -o $tmp HEAD
    if ($LASTEXITCODE -ne 0) { throw 'git archive failed' }
    $count = (git -C $root ls-tree -r --name-only HEAD | Measure-Object).Count
} else {
    Add-Type -AssemblyName System.IO.Compression
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    # -z 以 NUL 分隔,避免特殊字元的檔名被引號跳脫
    $raw = git -C $root -c core.quotepath=off ls-files -z -c -o --exclude-standard
    $files = ($raw -join "`0") -split "`0" | Where-Object { $_ } | Sort-Object -Unique |
        Where-Object { $name = Split-Path $_ -Leaf; -not ($excluded | Where-Object { $name -like $_ }) }
    $count = 0
    $zip = [IO.Compression.ZipFile]::Open($tmp, 'Create')
    try {
        foreach ($rel in $files) {
            $full = Join-Path $root $rel
            if (-not (Test-Path -LiteralPath $full -PathType Leaf)) { continue }  # 已刪除但尚未提交
            if ([IO.Path]::GetFullPath($full) -in @($Output, $tmp)) { continue }  # 輸出檔在 repo 內時跳過自己
            $entry = "$prefix/" + ($rel -replace '\\', '/')
            [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, $full, $entry, 'Optimal')
            $count++
        }
    } finally { $zip.Dispose() }
}

Move-Item -LiteralPath $tmp -Destination $Output -Force
$mb = [math]::Round((Get-Item $Output).Length / 1MB, 2)
Write-Host "Packed $count files ($mb MB) -> $Output"
