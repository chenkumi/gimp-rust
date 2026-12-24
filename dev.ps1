<#
.SYNOPSIS
  Dev launcher: sets up the toolchain environment, then builds and runs one of the project's targets.

.EXAMPLE
  .\dev.ps1                       # NSH canvas prototype (the chosen UI framework); drag with the left button to paint
  .\dev.ps1 nsh -Size 4000x3000   # smaller image, starts faster
  .\dev.ps1 nsh -Scenario         # scripted benchmark; writes bench-nsh-app.txt and exits (keep the window visible)
  .\dev.ps1 gpui                  # GPUI canvas prototype
  .\dev.ps1 live                  # live-stroke latency, no UI
  .\dev.ps1 bench-view -ExtraArgs '--profile','--repeat','15'   # 4K multi-layer compositing benchmark
  .\dev.ps1 test                  # whole workspace test suite
#>
[CmdletBinding()]
param(
    [ValidateSet('nsh', 'gpui', 'gpu', 'live', 'headless', 'bench', 'bench-view', 'test')]
    [string]$Target = 'nsh',

    # Image size for the canvas prototypes, e.g. 8000x6000 (default) or 4000x3000.
    [string]$Size,

    # nsh: run the scripted workload instead of waiting for input.
    [switch]$Scenario,

    # nsh: after every stroke write stroke-trace.txt (pointer event rate, spacing, and how long until the screen shows it).
    [switch]$Trace,

    # Debug build instead of an optimised one (much slower at runtime).
    [switch]$DebugBuild,

    # Extra arguments passed to the program (bench / bench-view / gpu).
    [string[]]$ExtraArgs
)

$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot

# --- toolchain environment (cargo and its cache live on D:, see CLAUDE.md) ---
$cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
if (($env:Path -split ';') -notcontains $cargoBin) { $env:Path += ";$cargoBin" }
$env:CARGO_HOME = 'D:\cargo-home'
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    throw "cargo not found. Expected it in $cargoBin (rustup)."
}

# NSH (QuickJS bindings) needs libclang; the GPU prototype pulls in the same crates through nsh-gpu.
function Use-Llvm {
    $llvm = 'D:\LLVM\bin'
    if (-not (Test-Path $llvm)) { throw "LLVM not found at $llvm (needed to build NSH)." }
    if (($env:Path -split ';') -notcontains $llvm) { $env:Path += ";$llvm" }
    $env:LIBCLANG_PATH = $llvm
    $env:RUST_MIN_STACK = '268435456'
}

# Benchmarks use the fully optimised 'dist' profile; everything else 'release', which builds fast. (GPUI has no 'dist'.)
$bench = $Scenario -or $Target -in 'live', 'headless', 'bench', 'bench-view'
$profileName = if ($DebugBuild) { 'debug' } elseif ($bench -and $Target -ne 'gpui') { 'dist' } else { 'release' }
$profileArgs = switch ($profileName) { 'debug' { @() } 'release' { @('--release') } 'dist' { @('--profile', 'dist') } }
if ($Size) {
    if ($Size -notmatch '^\d+x\d+$') { throw "-Size must look like 8000x6000, got '$Size'" }
    $env:CANVAS_SIZE = $Size
}

function Invoke-Cargo {
    param([string]$Dir, [string[]]$CargoArgs, [switch]$QuietOnSuccess)
    Push-Location $Dir
    try {
        # cargo writes progress to stderr; do not let that turn into a terminating error.
        $ErrorActionPreference = 'Continue'
        if ($QuietOnSuccess) {
            # Warnings from dependencies outside this repo (NSH) are noise; show the output only if the build fails.
            $out = & cargo @CargoArgs 2>&1 | ForEach-Object { "$_" }
            if ($LASTEXITCODE -ne 0) { $out | Write-Host }
        }
        else { & cargo @CargoArgs }
        if ($LASTEXITCODE -ne 0) { throw "cargo $($CargoArgs -join ' ') failed (exit $LASTEXITCODE)" }
    }
    finally { Pop-Location }
}

switch ($Target) {
    'nsh' {
        Use-Llvm
        $dir = Join-Path $root 'prototypes\nsh-canvas'
        # Build first (incremental), then start the exe directly so the window is a normal, visible one.
        Invoke-Cargo $dir (@('build') + $profileArgs) -QuietOnSuccess
        $exe = Join-Path $dir "target\$profileName\nsh-canvas.exe"
        if ($Scenario) { $env:CANVAS_SCENARIO = '1' } else { Remove-Item Env:CANVAS_SCENARIO -ErrorAction SilentlyContinue }
        if ($Trace) { $env:CANVAS_TRACE = '1' } else { Remove-Item Env:CANVAS_TRACE -ErrorAction SilentlyContinue }
        Write-Host "Starting $exe  (left-drag paints, right-drag pans, wheel zooms)" -ForegroundColor Cyan
        Push-Location $dir
        try { & $exe } finally { Pop-Location }
    }
    'gpui' {
        $dir = Join-Path $root 'prototypes\gpui-canvas'
        $a = @('run') + $profileArgs
        if ($Scenario) { $a += @('--', '--scenario') }
        Invoke-Cargo $dir $a
    }
    'gpu' {
        Use-Llvm
        $a = @('run') + $profileArgs
        if ($ExtraArgs) { $a += @('--') + $ExtraArgs }
        Invoke-Cargo (Join-Path $root 'prototypes\gpu-composite') $a
    }
    'live' {
        Invoke-Cargo $root (@('run') + $profileArgs + @('-p', 'app-core', '--example', 'live_stroke') + $(if ($Size) { @('--', $Size) } else { @() }))
    }
    'headless' {
        Invoke-Cargo $root (@('run') + $profileArgs + @('-p', 'app-core', '--example', 'headless'))
    }
    'bench' {
        $a = @('run') + $profileArgs + @('-p', 'gimp-cli', '--', 'bench')
        if ($ExtraArgs) { $a += $ExtraArgs }
        Invoke-Cargo $root $a
    }
    'bench-view' {
        $a = @('run') + $profileArgs + @('-p', 'gimp-cli', '--', 'bench-view')
        if ($ExtraArgs) { $a += $ExtraArgs }
        Invoke-Cargo $root $a
    }
    'test' {
        Invoke-Cargo $root @('test', '--workspace')
    }
}
