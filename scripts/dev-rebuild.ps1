<#
.SYNOPSIS
    One-command Zero-Rust dev rebuild, seed fixed-point refresh, cold-start verification, and tool builder for Dado.
.DESCRIPTION
    Derives repository root dynamically from $PSScriptRoot and executes the full Zero-Rust dev pipeline:
      1. Regenerates target/embedded_rt.c from runtime_c/ (scripts/gen_embedded_rt.ps1).
      2. Rebuilds target/dado.exe from selfhost/cli/main.dado (scripts/bootstrap.ps1 -FromSource).
      3. Unless -SkipSeed: runs `dado bootstrap selfhost/cli/main.dado -o selfhost/bootstrap.c.gz`,
         verifies `fixed_point: true`, and runs cold-start `scripts/bootstrap.ps1` from the new seed.
      4. Unless -SkipTools: rebuilds target/gate.exe, target/fuzz.exe, target/lens.exe, target/bench.exe, and target/mcp.exe
         using the freshly built target/dado.exe.
      5. If -RunTests: runs `target/dado.exe run tests/mod.dado -- --dado_bin target/dado.exe`
         (from repo root) and verifies all suites pass.
.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts/dev-rebuild.ps1
    powershell -ExecutionPolicy Bypass -File scripts/dev-rebuild.ps1 -SkipSeed -SkipTools
    powershell -ExecutionPolicy Bypass -File scripts/dev-rebuild.ps1 -RunTests
#>
param(
    [switch]$SkipSeed,
    [switch]$SkipTools,
    [switch]$RunTests,
    [string]$Cc = ""
)

$ErrorActionPreference = "Stop"
$SwTotal = [System.Diagnostics.Stopwatch]::StartNew()

$ScriptDir = if (-not [string]::IsNullOrWhiteSpace($PSScriptRoot)) {
    $PSScriptRoot
} else {
    Split-Path -Parent $MyInvocation.MyCommand.Path
}
$RepoRoot = (Resolve-Path (Join-Path $ScriptDir "..")).Path
$TargetDir = Join-Path $RepoRoot "target"
$DadoBin = Join-Path $TargetDir "dado.exe"
$GenRtScript = Join-Path $ScriptDir "gen_embedded_rt.ps1"
$BootstrapScript = Join-Path $ScriptDir "bootstrap.ps1"

$StageTimings = New-Object System.Collections.Generic.List[object]

function Add-StageTiming {
    param(
        [string]$Name,
        [long]$ElapsedMs,
        [string]$Detail = ""
    )
    $StageTimings.Add([PSCustomObject]@{
        Stage  = $Name
        Ms     = $ElapsedMs
        Detail = $Detail
    })
}

function Invoke-NativeChecked {
    param(
        [string]$Exe,
        [string[]]$Arguments,
        [string]$StageLabel
    )
    $errFile = [System.IO.Path]::GetTempFileName()
    $prevEap = $ErrorActionPreference
    try {
        $ErrorActionPreference = "Continue"
        $global:LASTEXITCODE = 0
        $stdoutLines = & $Exe @Arguments 2> $errFile
        $exitCode = $LASTEXITCODE
        $stderrText = ""
        if (Test-Path -LiteralPath $errFile) {
            $stderrText = [System.IO.File]::ReadAllText($errFile).Trim()
        }
        $stdoutText = (($stdoutLines | ForEach-Object { "$_" }) -join "`n").Trim()
        if ($exitCode -ne 0) {
            $combined = if ($stderrText) { "$stdoutText`n[stderr]`n$stderrText" } else { $stdoutText }
            throw "$StageLabel failed with exit code ${exitCode}:`n$combined"
        }
        return $stdoutText
    } finally {
        $ErrorActionPreference = $prevEap
        if (Test-Path -LiteralPath $errFile) {
            Remove-Item -LiteralPath $errFile -Force -ErrorAction SilentlyContinue
        }
    }
}

Push-Location $RepoRoot
try {
    # -------------------------------------------------------------------------
    # Stage 1: Regenerate embedded C99 runtime
    # -------------------------------------------------------------------------
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    Write-Host "[Stage 1] Regenerating embedded C99 runtime (scripts/gen_embedded_rt.ps1)..."
    $global:LASTEXITCODE = 0
    & $GenRtScript
    if (-not $? -or ($LASTEXITCODE -ne 0)) {
        throw "Stage 1 failed: scripts/gen_embedded_rt.ps1 returned exit code $LASTEXITCODE"
    }
    $sw.Stop()
    Add-StageTiming -Name "gen_embedded_rt" -ElapsedMs $sw.ElapsedMilliseconds
    Write-Host ("  -> OK ({0} ms)" -f $sw.ElapsedMilliseconds)

    # -------------------------------------------------------------------------
    # Stage 2: From-source build of target/dado.exe
    # -------------------------------------------------------------------------
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    Write-Host "[Stage 2] Building target/dado.exe from source (scripts/bootstrap.ps1 -FromSource)..."
    $global:LASTEXITCODE = 0
    if ([string]::IsNullOrWhiteSpace($Cc)) {
        & $BootstrapScript -FromSource
    } else {
        & $BootstrapScript -FromSource -Cc $Cc
    }
    if (-not $? -or ($LASTEXITCODE -ne 0)) {
        throw "Stage 2 failed: scripts/bootstrap.ps1 -FromSource returned exit code $LASTEXITCODE"
    }
    if (-not (Test-Path -LiteralPath $DadoBin)) {
        throw "Stage 2 failed: expected binary not found at $DadoBin"
    }
    $sw.Stop()
    Add-StageTiming -Name "bootstrap_from_source" -ElapsedMs $sw.ElapsedMilliseconds
    Write-Host ("  -> OK ({0} ms)" -f $sw.ElapsedMilliseconds)

    # -------------------------------------------------------------------------
    # Stage 3: Refresh selfhost/bootstrap.c.gz (fixed point) + cold-start check
    # -------------------------------------------------------------------------
    if (-not $SkipSeed) {
        $swSeed = [System.Diagnostics.Stopwatch]::StartNew()
        Write-Host "[Stage 3a] Running fixed-point bootstrap -> selfhost/bootstrap.c.gz..."
        $bootArgs = @("bootstrap", "selfhost/cli/main.dado", "-o", "selfhost/bootstrap.c.gz")
        if (-not [string]::IsNullOrWhiteSpace($Cc)) {
            $bootArgs += @("--cc", $Cc)
        }
        $bootRaw = Invoke-NativeChecked -Exe $DadoBin -Arguments $bootArgs -StageLabel "Stage 3a (dado bootstrap)"
        try {
            $bootObj = $bootRaw | ConvertFrom-Json
        } catch {
            throw "Stage 3a failed: could not parse JSON output from dado bootstrap:`n$bootRaw"
        }
        if (($bootObj.ok -ne $true) -or ($bootObj.fixed_point -ne $true)) {
            throw "Stage 3a failed: bootstrap did not reach fixed point (ok=$($bootObj.ok), fixed_point=$($bootObj.fixed_point)):`n$bootRaw"
        }
        $swSeed.Stop()
        $shaStr = if ($null -ne $bootObj.c_sha256) { [string]$bootObj.c_sha256 } else { "" }
        $shaShort = if ($shaStr.Length -gt 12) { $shaStr.Substring(0, 12) + "..." } else { $shaStr }
        $seedDetail = "stages=$($bootObj.stages), gz=$($bootObj.c_gz_bytes)B, sha256=$shaShort"
        Add-StageTiming -Name "bootstrap_seed" -ElapsedMs $swSeed.ElapsedMilliseconds -Detail $seedDetail
        Write-Host ("  -> OK ({0} ms; {1})" -f $swSeed.ElapsedMilliseconds, $seedDetail)

        $swCold = [System.Diagnostics.Stopwatch]::StartNew()
        Write-Host "[Stage 3b] Verifying zero-dependency cold-start bootstrap (scripts/bootstrap.ps1)..."
        $global:LASTEXITCODE = 0
        if ([string]::IsNullOrWhiteSpace($Cc)) {
            & $BootstrapScript
        } else {
            & $BootstrapScript -Cc $Cc
        }
        if (-not $? -or ($LASTEXITCODE -ne 0)) {
            throw "Stage 3b failed: cold-start scripts/bootstrap.ps1 returned exit code $LASTEXITCODE"
        }
        $swCold.Stop()
        Add-StageTiming -Name "cold_start_verify" -ElapsedMs $swCold.ElapsedMilliseconds
        Write-Host ("  -> OK ({0} ms)" -f $swCold.ElapsedMilliseconds)
    } else {
        Write-Host "[Stage 3] Skipped (-SkipSeed)."
    }

    # -------------------------------------------------------------------------
    # Stage 4: Rebuild native companion tools (gate, fuzz, lens, bench, mcp)
    # -------------------------------------------------------------------------
    if (-not $SkipTools) {
        $swTools = [System.Diagnostics.Stopwatch]::StartNew()
        Write-Host "[Stage 4] Rebuilding native tools (gate, fuzz, lens, bench, mcp)..."
        $Tools = @(
            @{ Name = "gate";  Entry = "packages/gate/mod.dado";  Out = "target/gate.exe" },
            @{ Name = "fuzz";  Entry = "packages/fuzz/mod.dado";  Out = "target/fuzz.exe" },
            @{ Name = "lens";  Entry = "packages/lens/mod.dado";  Out = "target/lens.exe" },
            @{ Name = "bench"; Entry = "packages/bench/mod.dado"; Out = "target/bench.exe" },
            @{ Name = "mcp";   Entry = "packages/mcp/mod.dado";   Out = "target/mcp.exe" }
        )
        foreach ($tool in $Tools) {
            $swOne = [System.Diagnostics.Stopwatch]::StartNew()
            $buildArgs = @("build", $tool.Entry, "--native", "-o", $tool.Out)
            if (-not [string]::IsNullOrWhiteSpace($Cc)) {
                $buildArgs += @("--cc", $Cc)
            }
            $buildRaw = Invoke-NativeChecked -Exe $DadoBin -Arguments $buildArgs -StageLabel ("Stage 4 (build $($tool.Name))")
            try {
                $buildObj = $buildRaw | ConvertFrom-Json
            } catch {
                throw "Stage 4 failed: invalid JSON while building $($tool.Name):`n$buildRaw"
            }
            if ($buildObj.ok -ne $true) {
                throw "Stage 4 failed: building $($tool.Name) returned ok=false:`n$buildRaw"
            }
            $swOne.Stop()
            $detail = "$($tool.Out) ($($buildObj.size_bytes) bytes)"
            Add-StageTiming -Name ("tool_" + $tool.Name) -ElapsedMs $swOne.ElapsedMilliseconds -Detail $detail
            Write-Host ("  -> {0,-6} OK ({1} ms; {2})" -f $tool.Name, $swOne.ElapsedMilliseconds, $detail)
        }
        $swTools.Stop()
        Write-Host ("  -> All $($Tools.Count) tools rebuilt ({0} ms total)" -f $swTools.ElapsedMilliseconds)
    } else {
        Write-Host "[Stage 4] Skipped (-SkipTools)."
    }

    # -------------------------------------------------------------------------
    # Stage 5: Optional full test suite execution
    # -------------------------------------------------------------------------
    if ($RunTests) {
        $swTest = [System.Diagnostics.Stopwatch]::StartNew()
        Write-Host "[Stage 5] Running test suite (tests/mod.dado)..."
        $testArgs = @("run", "tests/mod.dado", "--", "--dado_bin", "target/dado.exe")
        $testRaw = Invoke-NativeChecked -Exe $DadoBin -Arguments $testArgs -StageLabel "Stage 5 (tests/mod.dado)"
        try {
            $testObj = $testRaw | ConvertFrom-Json
        } catch {
            throw "Stage 5 failed: could not parse JSON output from tests/mod.dado:`n$testRaw"
        }
        $suiteOut = $testObj.out
        if (($testObj.ok -ne $true) -or ($null -eq $suiteOut) -or ($suiteOut.ok -ne $true)) {
            $summary = if ($null -ne $suiteOut -and $suiteOut.summary) { $suiteOut.summary } else { "unknown failure" }
            throw "Stage 5 failed: $summary`n$testRaw"
        }
        $swTest.Stop()
        Add-StageTiming -Name "tests" -ElapsedMs $swTest.ElapsedMilliseconds -Detail $suiteOut.summary
        Write-Host ("  -> OK ({0} ms; {1})" -f $swTest.ElapsedMilliseconds, $suiteOut.summary)
    } else {
        Write-Host "[Stage 5] Skipped (pass -RunTests to execute tests/mod.dado)."
    }

    $SwTotal.Stop()
    Write-Host ""
    Write-Host ("dev-rebuild completed in {0} ms:" -f $SwTotal.ElapsedMilliseconds)
    foreach ($st in $StageTimings) {
        if ([string]::IsNullOrWhiteSpace($st.Detail)) {
            Write-Host ("  {0,-24} {1,7} ms" -f $st.Stage, $st.Ms)
        } else {
            Write-Host ("  {0,-24} {1,7} ms  ({2})" -f $st.Stage, $st.Ms, $st.Detail)
        }
    }
} finally {
    Pop-Location
}
