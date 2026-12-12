<#
.SYNOPSIS
    Zero-dependency cold-start bootstrap and from-source builder for Dado (`target/dado.exe`).
.DESCRIPTION
    Default mode (cold start, zero Rust / zero existing dado binary required):
      1. Generates `target/embedded_rt.c` from `runtime_c/` via `scripts/gen_embedded_rt.ps1`.
      2. Amalgamates `runtime_c/parts/*.h` + decompressed `selfhost/bootstrap.c.gz` -> `target/bootstrap_full.c`.
      3. Compiles and links `target/dado.exe` with strict C99 `-O2 -s -Wall -Wextra -Werror`.

    `-FromSource` mode:
      Uses an existing `target/dado.exe` (or `-DadoBin`) to compile `selfhost/cli/main.dado`
      directly from Dado source, refreshing `runtime_c/parts/*.h` and `target/embedded_rt.c`,
      and safely replacing `target/dado.exe`.
.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts/bootstrap.ps1
    powershell -ExecutionPolicy Bypass -File scripts/bootstrap.ps1 -FromSource
#>
param(
    [switch]$FromSource,
    [string]$DadoBin = "",
    [string]$Cc = "",
    [string]$OutFile = "",
    [string]$SeedFile = "",
    [string]$RuntimeDir = ""
)

$ErrorActionPreference = "Stop"
$SwTotal = [System.Diagnostics.Stopwatch]::StartNew()

$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$RepoRoot = (Resolve-Path (Join-Path $ScriptDir "..")).Path
$TargetDir = Join-Path $RepoRoot "target"

if ([string]::IsNullOrWhiteSpace($RuntimeDir)) {
    $RuntimeDir = Join-Path $RepoRoot "runtime_c"
}
if ([string]::IsNullOrWhiteSpace($SeedFile)) {
    $SeedFile = Join-Path $RepoRoot "selfhost\bootstrap.c.gz"
}
if ([string]::IsNullOrWhiteSpace($OutFile)) {
    $OutFile = Join-Path $TargetDir "dado.exe"
}

$PartsDir = Join-Path $RuntimeDir "parts"
$CliHostC = Join-Path $RuntimeDir "cli_host.c"
$CliEntry = Join-Path $RepoRoot "selfhost\cli\main.dado"

if (-not (Test-Path -LiteralPath $PartsDir)) {
    throw "Runtime parts directory not found: $PartsDir"
}
if (-not (Test-Path -LiteralPath $CliHostC)) {
    throw "CLI host bridge not found: $CliHostC"
}

# Detect C99 compiler if not specified
if ([string]::IsNullOrWhiteSpace($Cc)) {
    foreach ($cand in @("clang", "gcc", "cc")) {
        $cmd = Get-Command $cand -ErrorAction SilentlyContinue
        if ($null -ne $cmd) {
            $Cc = $cand
            break
        }
    }
    if ([string]::IsNullOrWhiteSpace($Cc)) {
        throw "No C99 compiler found (tried clang, gcc, cc). Install clang or gcc, or pass -Cc <compiler>."
    }
}

if (-not (Test-Path -LiteralPath $TargetDir)) {
    [void](New-Item -ItemType Directory -Path $TargetDir -Force)
}
$OutParent = Split-Path -Parent $OutFile
if (-not [string]::IsNullOrWhiteSpace($OutParent) -and -not (Test-Path -LiteralPath $OutParent)) {
    [void](New-Item -ItemType Directory -Path $OutParent -Force)
}

$Utf8NoBom = New-Object System.Text.UTF8Encoding($false)

function Read-AmalgamatedRuntime {
    param([string]$Dir)
    $PartFiles = @(Get-ChildItem -LiteralPath $Dir -File -Filter "*.h")
    if ($PartFiles.Count -eq 0) {
        throw "No *.h part files found in $Dir"
    }
    [System.Array]::Sort(
        $PartFiles,
        [System.Comparison[System.IO.FileInfo]]{
            param($a, $b)
            return [System.StringComparer]::Ordinal.Compare($a.Name, $b.Name)
        }
    )
    $Sb = New-Object System.Text.StringBuilder(524288)
    [void]$Sb.Append("#ifndef DADO_ENABLE_EXTERN`n#define DADO_ENABLE_EXTERN 1`n#endif`n")
    foreach ($pf in $PartFiles) {
        [void]$Sb.Append([System.IO.File]::ReadAllText($pf.FullName, $Utf8NoBom))
    }
    [void]$Sb.Append("`n")
    return $Sb.ToString()
}

function Split-AmalgamatedRuntime {
    param([string]$RtText)
    $Norm = $RtText.Replace("`r`n", "`n")
    $Lines = $Norm.Split("`n")
    $DeclList = New-Object System.Collections.Generic.List[string]($Lines.Length)
    $ImplList = New-Object System.Collections.Generic.List[string]($Lines.Length)
    $i = 0
    $n = $Lines.Length
    while ($i -lt $n) {
        $line = $Lines[$i]
        $trimmed = $line.Trim()
        if ($trimmed -eq "#ifdef DADO_ENABLE_EXTERN") {
            $ImplList.Add($line)
            $i++
            $depth = 1
            while (($i -lt $n) -and ($depth -gt 0)) {
                $bl = $Lines[$i]
                $bt = $bl.Trim()
                $ImplList.Add($bl)
                if ($bt.StartsWith("#if")) { $depth++ }
                elseif ($bt.StartsWith("#endif")) { $depth-- }
                $i++
            }
            continue
        }
        if ((-not $line.StartsWith("static ")) -or $line.StartsWith("static inline ")) {
            $DeclList.Add($line)
            $ImplList.Add($line)
            $i++
            continue
        }
        $rest = $line.Substring(7)
        if ($rest.StartsWith("struct {")) {
            $ImplList.Add($rest)
            $i++
            while ($i -lt $n) {
                $sl = $Lines[$i]
                $ImplList.Add($sl)
                $i++
                if ($sl -eq "};") { break }
            }
            continue
        }
        $lp = $rest.IndexOf("(")
        $eq = $rest.IndexOf("=")
        $isFn = ($lp -ge 0) -and (($eq -lt 0) -or ($lp -lt $eq))
        if ($isFn) {
            if ($trimmed.EndsWith(";")) {
                $ImplList.Add($rest)
                $DeclList.Add("extern " + $rest)
                $i++
                continue
            }
            $hdrParts = New-Object System.Collections.Generic.List[string]
            $hdrParts.Add($rest)
            $ImplList.Add($rest)
            $curT = $trimmed
            while ((-not $curT.EndsWith("{")) -and (($i + 1) -lt $n)) {
                $i++
                $hl = $Lines[$i]
                $hdrParts.Add($hl)
                $ImplList.Add($hl)
                $curT = $hl.Trim()
            }
            $hdrJoined = ([string]::Join("`n", $hdrParts)).Trim()
            if ($hdrJoined.EndsWith("{")) {
                $hdrJoined = $hdrJoined.Substring(0, $hdrJoined.Length - 1).Trim()
            }
            $DeclList.Add("extern " + $hdrJoined + ";")
            $i++
            while ($i -lt $n) {
                $bl = $Lines[$i]
                $ImplList.Add($bl)
                $i++
                if ($bl -eq "}") { break }
            }
            continue
        }
        $ImplList.Add($rest)
        if ($eq -ge 0) {
            $lhs = $rest.Substring(0, $eq).Trim()
            $DeclList.Add("extern " + $lhs + ";")
        } else {
            $DeclList.Add("extern " + $rest)
        }
        if (-not $trimmed.EndsWith(";")) {
            $i++
            while ($i -lt $n) {
                $vl = $Lines[$i]
                $ImplList.Add($vl)
                $i++
                if ($vl -eq "};") { break }
            }
        } else {
            $i++
        }
    }
    return @{
        DeclH = ([string]::Join("`n", $DeclList)) + "`n"
        ImplC = ([string]::Join("`n", $ImplList)) + "`n"
    }
}

function Get-Sha256Hex32 {
    param([string]$Text)
    $sha = [System.Security.Cryptography.SHA256]::Create()
    try {
        $bytes = $Utf8NoBom.GetBytes($Text)
        $hash = $sha.ComputeHash($bytes)
        return ([System.BitConverter]::ToString($hash).Replace("-", "").ToLowerInvariant()).Substring(0, 32)
    } finally {
        $sha.Dispose()
    }
}

function Invoke-ParallelCcJobs {
    param(
        [string]$Compiler,
        [object[]]$Jobs,
        [int]$MaxParallel
    )
    if ($Jobs.Count -eq 0) { return @() }
    $par = [Math]::Min($MaxParallel, $Jobs.Count)
    if ($par -lt 1) { $par = 1 }
    $pool = [System.Management.Automation.Runspaces.RunspaceFactory]::CreateRunspacePool(1, $par)
    $pool.Open()
    $handles = New-Object System.Collections.Generic.List[object]
    $scriptBlock = {
        param($CcBin, $ArgList)
        $psi = New-Object System.Diagnostics.ProcessStartInfo
        $psi.FileName = $CcBin
        $psi.UseShellExecute = $false
        $psi.RedirectStandardOutput = $true
        $psi.RedirectStandardError = $true
        $psi.CreateNoWindow = $true
        $quoted = New-Object System.Collections.Generic.List[string]
        foreach ($a in $ArgList) {
            # MSVCRT / CommandLineToArgvW-compliant quoting: backslash runs are literal
            # unless they precede a '"' (or the closing quote), where they are doubled.
            $s = [string]$a
            if ($s.Length -gt 0 -and $s.IndexOfAny([char[]]@(' ', "`t", "`n", "`v", '"')) -lt 0) {
                $quoted.Add($s)
                continue
            }
            $sb = New-Object System.Text.StringBuilder
            [void]$sb.Append([char]34)
            $bs = 0
            foreach ($ch in $s.ToCharArray()) {
                if ($ch -eq [char]92) {
                    $bs++
                } elseif ($ch -eq [char]34) {
                    [void]$sb.Append([char]92, (2 * $bs) + 1)
                    [void]$sb.Append([char]34)
                    $bs = 0
                } else {
                    if ($bs -gt 0) { [void]$sb.Append([char]92, $bs) }
                    $bs = 0
                    [void]$sb.Append($ch)
                }
            }
            if ($bs -gt 0) { [void]$sb.Append([char]92, 2 * $bs) }
            [void]$sb.Append([char]34)
            $quoted.Add($sb.ToString())
        }
        $psi.Arguments = [string]::Join(" ", $quoted)
        $proc = [System.Diagnostics.Process]::Start($psi)
        $errTask = $proc.StandardError.ReadToEndAsync()
        $stdout = $proc.StandardOutput.ReadToEnd()
        $proc.WaitForExit()
        $stderr = $errTask.GetAwaiter().GetResult()
        return @{
            Code   = $proc.ExitCode
            Stdout = $stdout
            Stderr = $stderr
        }
    }
    try {
        foreach ($j in $Jobs) {
            $ps = [powershell]::Create()
            $ps.RunspacePool = $pool
            [void]$ps.AddScript($scriptBlock).AddArgument($Compiler).AddArgument($j.Args)
            $handles.Add(@{ Ps = $ps; Async = $ps.BeginInvoke(); Job = $j })
        }
        $results = New-Object object[] $Jobs.Count
        for ($idx = 0; $idx -lt $handles.Count; $idx++) {
            $h = $handles[$idx]
            try {
                $res = $h.Ps.EndInvoke($h.Async)
                $results[$idx] = $res[0]
            } finally {
                $h.Ps.Dispose()
            }
        }
        return $results
    } finally {
        $pool.Close()
        $pool.Dispose()
    }
}

function Test-CacheFile {
    param([string]$Path)
    $item = Get-Item -LiteralPath $Path -ErrorAction SilentlyContinue
    return ($item -is [System.IO.FileInfo] -and $item.Length -gt 0)
}

# Atomically publishes $Tmp as $Dst in a content-addressed cache shared by concurrent
# builds: never overwrites an existing entry another process may be reading. Returns
# $true when $Dst is nonempty afterwards (published by us or by a concurrent builder; $Tmp
# is removed), $false when publishing failed and $Tmp is left for the caller.
function Publish-CacheFile {
    param([string]$Tmp, [string]$Dst)
    try {
        [System.IO.File]::Move($Tmp, $Dst)
        return $true
    } catch {
        if (Test-CacheFile -Path $Dst) {
            Remove-Item -LiteralPath $Tmp -Force -ErrorAction SilentlyContinue
            return $true
        }
        return $false
    }
}
# Serialize builds that share generated files in the same checkout. Other
# checkouts can still build concurrently and publish to the same cache.
function Enter-BootstrapLock {
    param([string]$Path)
    $key = Get-Sha256Hex32 -Text ($Path.ToLowerInvariant())
    $mutex = [System.Threading.Mutex]::new($false, "dado_bootstrap_$key")
    try {
        [void]$mutex.WaitOne()
    } catch [System.Threading.AbandonedMutexException] {
        # The previous builder exited. WaitOne transferred ownership to us.
    }
    return $mutex
}

$PrivateObjects = New-Object System.Collections.Generic.List[string]
$BuildLock = Enter-BootstrapLock -Path $TargetDir
try {
# Step 1: Generate target/embedded_rt.c
$SwGen = [System.Diagnostics.Stopwatch]::StartNew()
$EmbeddedRtC = Join-Path $TargetDir "embedded_rt.c"
Write-Host "[1/3] Generating $EmbeddedRtC from $RuntimeDir..."
& (Join-Path $ScriptDir "gen_embedded_rt.ps1") -RuntimeDir $RuntimeDir -OutFile $EmbeddedRtC
if (-not $?) { throw "gen_embedded_rt.ps1 failed" }
$SwGen.Stop()

# Step 2: Prepare C99 translation unit(s) (split parallel fast path for -FromSource, single-file for cold-start)
$SwPrep = [System.Diagnostics.Stopwatch]::StartNew()
$FullCPath = Join-Path $TargetDir "bootstrap_full.c"
$UseSplitSource = $false
$SplitDir = Join-Path $TargetDir "bootstrap_split"
$SplitManifest = $null
$SplitRt = $null

if ($FromSource) {
    if ([string]::IsNullOrWhiteSpace($DadoBin)) {
        $DadoBin = Join-Path $TargetDir "dado.exe"
    }
    if (-not (Test-Path -LiteralPath $DadoBin)) {
        throw "-FromSource requires an existing dado binary (checked '$DadoBin'). Run without -FromSource first for cold-start bootstrap."
    }
    Write-Host "[2/3] Compiling $CliEntry to split C99 using $DadoBin..."
    if (Test-Path -LiteralPath $SplitDir) {
        Remove-Item -LiteralPath $SplitDir -Recurse -Force -ErrorAction SilentlyContinue
    }
    $prevEap = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    $SplitOut = & $DadoBin build $CliEntry --emit-split $SplitDir 2>&1
    $SplitExit = $LASTEXITCODE
    $ErrorActionPreference = $prevEap

    $ManPath = Join-Path $SplitDir "split_manifest.json"
    if (($SplitExit -eq 0) -and (Test-Path -LiteralPath $ManPath)) {
        $UseSplitSource = $true
        $SplitManifest = [System.IO.File]::ReadAllText($ManPath, $Utf8NoBom) | ConvertFrom-Json
        # Refresh split runtime header/impl from current runtime_c/parts/*.h on disk
        $RtRawParts = Read-AmalgamatedRuntime -Dir $PartsDir
        # Strip the leading #ifndef DADO_ENABLE_EXTERN prefix before splitting (passed via -D on rt_impl.c)
        $RtPrefix = "#ifndef DADO_ENABLE_EXTERN`n#define DADO_ENABLE_EXTERN 1`n#endif`n"
        if ($RtRawParts.StartsWith($RtPrefix)) {
            $RtRawParts = $RtRawParts.Substring($RtPrefix.Length)
        }
        $SplitRt = Split-AmalgamatedRuntime -RtText $RtRawParts
        [System.IO.File]::WriteAllText((Join-Path $SplitDir "dado_rt_decl.h"), $SplitRt.DeclH, $Utf8NoBom)
        [System.IO.File]::WriteAllText((Join-Path $SplitDir "dado_rt_impl.c"), $SplitRt.ImplC, $Utf8NoBom)
    } else {
        Write-Host "  (--emit-split unavailable in existing binary; falling back to single-file --emit-c)"
        $EmittedPath = Join-Path $TargetDir "bootstrap_emitted.c"
        $EmitOut = & $DadoBin build $CliEntry --emit-c $EmittedPath 2>&1
        if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath $EmittedPath)) {
            throw "Failed to emit C99 from '$CliEntry' using '$DadoBin': $EmitOut"
        }
        $EmittedText = [System.IO.File]::ReadAllText($EmittedPath, $Utf8NoBom)
        $Marker = "/* === Generated by Dado Self-Hosted C99 Backend (codegen_c.dado) === */"
        $Idx = $EmittedText.IndexOf($Marker, [System.StringComparison]::Ordinal)
        if ($Idx -ge 0) {
            $CBody = $EmittedText.Substring($Idx)
            $RtHeader = Read-AmalgamatedRuntime -Dir $PartsDir
            [System.IO.File]::WriteAllText($FullCPath, ($RtHeader + $CBody), $Utf8NoBom)
        } else {
            [System.IO.File]::WriteAllText($FullCPath, $EmittedText, $Utf8NoBom)
        }
        Remove-Item -LiteralPath $EmittedPath -Force -ErrorAction SilentlyContinue
    }
} else {
    if (-not (Test-Path -LiteralPath $SeedFile)) {
        throw "Bootstrap C seed not found: $SeedFile"
    }
    Write-Host "[2/3] Decompressing $SeedFile and amalgamating runtime_c/parts/*.h..."
    $Fs = [System.IO.File]::OpenRead($SeedFile)
    try {
        $Gz = New-Object System.IO.Compression.GZipStream($Fs, [System.IO.Compression.CompressionMode]::Decompress)
        try {
            $Sr = New-Object System.IO.StreamReader($Gz, $Utf8NoBom)
            try {
                $CBody = $Sr.ReadToEnd()
            } finally {
                $Sr.Dispose()
            }
        } finally {
            $Gz.Dispose()
        }
    } finally {
        $Fs.Dispose()
    }
    $RtHeader = Read-AmalgamatedRuntime -Dir $PartsDir
    [System.IO.File]::WriteAllText($FullCPath, ($RtHeader + $CBody), $Utf8NoBom)
}
$SwPrep.Stop()

# Step 3: Compile & link with strict C99 -Werror and stripped binary (-s)
$SwCc = [System.Diagnostics.Stopwatch]::StartNew()
$CcVer = (& $Cc --version 2>&1 | Out-String)
$CcVerLower = $CcVer.ToLowerInvariant()
$IsMsvc = $CcVerLower.Contains("msvc") -and (-not $CcVerLower.Contains("gnu")) -and (-not $CcVerLower.Contains("mingw"))
$CcStem = [System.IO.Path]::GetFileNameWithoutExtension($Cc).ToLowerInvariant()
$IsClang = ($CcStem -ne "clang-cl") -and (-not $CcStem.StartsWith("clang-cl-")) -and $CcVerLower.Contains("clang")
$StackFlag = if ($IsMsvc) { "-Wl,/STACK:16777216" } else { "-Wl,--stack,16777216" }
$ObjExt = if ($IsMsvc) { ".obj" } else { ".o" }

# Stage to a temporary path first when rebuilding in-place on Windows
$StageOut = if ($FromSource -and (Test-Path -LiteralPath $OutFile)) {
    Join-Path $TargetDir "dado_new.exe"
} else {
    $OutFile
}

$CacheNote = ""
if ($UseSplitSource) {
    $CacheRootBase = if (-not [string]::IsNullOrWhiteSpace($env:LOCALAPPDATA)) { $env:LOCALAPPDATA } else { [System.IO.Path]::GetTempPath() }
    $PchCacheDir = Join-Path $CacheRootBase "dado\pch"
    $ObjCacheDir = Join-Path $PchCacheDir "obj_v1"
    if (-not (Test-Path -LiteralPath $ObjCacheDir)) {
        [void](New-Item -ItemType Directory -Path $ObjCacheDir -Force)
    }

    $BaseFlags = @(
        "-std=c99", "-O2", "-Wall", "-Wextra", "-Werror",
        "-Wno-unused-function", "-Wno-unused-parameter"
    )
    $UnitFlags = $BaseFlags + @("-DDADO_CLI_RAW_MAIN=1")
    $RtImplFlags = $BaseFlags + @("-DDADO_CLI_RAW_MAIN=1", "-DDADO_ENABLE_EXTERN=1")
    $CcIdHash = Get-Sha256Hex32 -Text ("boot-v1|" + $Cc + "|" + $CcVer + "|" + ($env:CPATH) + "|" + ($env:C_INCLUDE_PATH) + "|" + ($env:INCLUDE))
    $UnitFlagsKey = [string]::Join(" ", $UnitFlags)
    $RtFlagsKey = [string]::Join(" ", $RtImplFlags)
    $BaseFlagsKey = [string]::Join(" ", $BaseFlags)

    # Precompiled header for split runtime declarations (dado_rt_decl.h with -DDADO_CLI_RAW_MAIN=1)
    $DeclPchReady = $false
    $DeclPchPath = ""
    $DeclPchKey = ""
    if ($IsClang) {
        $DeclPchKey = Get-Sha256Hex32 -Text ("boot-decl-pch-v1|" + $CcIdHash + "|" + $UnitFlagsKey + "|" + $SplitRt.DeclH)
        $DeclHdrPath = Join-Path $PchCacheDir ("rt_decl_cli_" + $DeclPchKey + ".h")
        $DeclPchPath = Join-Path $PchCacheDir ("rt_decl_cli_" + $DeclPchKey + ".pch")
        # Keep orphan detection, header recreation and PCH publication together.
        $PchLock = Enter-BootstrapLock -Path $DeclPchPath
        try {
            if ((-not (Test-Path -LiteralPath $DeclHdrPath)) -and (Test-Path -LiteralPath $DeclPchPath)) {
                # Orphan PCH whose paired header vanished: drop it so it is rebuilt consistently.
                Remove-Item -LiteralPath $DeclPchPath -Force -ErrorAction SilentlyContinue
            }
            $DeclPchReady = (Test-Path -LiteralPath $DeclPchPath) -and (Test-Path -LiteralPath $DeclHdrPath)
            # A locked orphan cannot safely be paired with a newly generated header.
            if (-not (Test-Path -LiteralPath $DeclPchPath)) {
                if (-not (Test-Path -LiteralPath $DeclHdrPath)) {
                    $hdrTmp = Join-Path $PchCacheDir ("rt_decl_cli_" + $DeclPchKey + "_" + $PID + ".h.tmp")
                    [System.IO.File]::WriteAllText($hdrTmp, $SplitRt.DeclH, $Utf8NoBom)
                    if (-not (Publish-CacheFile -Tmp $hdrTmp -Dst $DeclHdrPath)) {
                        Remove-Item -LiteralPath $hdrTmp -Force -ErrorAction SilentlyContinue
                    }
                }
                if (Test-Path -LiteralPath $DeclHdrPath) {
                    $pchTmp = Join-Path $PchCacheDir ("rt_decl_cli_" + $DeclPchKey + "_" + $PID + ".pch.tmp")
                    $pArgs = $UnitFlags + @("-x", "c-header", $DeclHdrPath, "-o", $pchTmp)
                    & $Cc @pArgs
                    if ($LASTEXITCODE -eq 0 -and (Test-Path -LiteralPath $pchTmp)) {
                        if (-not (Publish-CacheFile -Tmp $pchTmp -Dst $DeclPchPath)) {
                            Remove-Item -LiteralPath $pchTmp -Force -ErrorAction SilentlyContinue
                        }
                        $DeclPchReady = Test-Path -LiteralPath $DeclPchPath
                    } else {
                        Remove-Item -LiteralPath $pchTmp -Force -ErrorAction SilentlyContinue
                    }
                }
            }
            if ($DeclPchReady) {
                $PchGeneration = (Get-Item -LiteralPath $DeclPchPath).LastWriteTimeUtc.Ticks
            }
        } finally {
            $PchLock.ReleaseMutex()
            $PchLock.Dispose()
        }
    }

    $CommonHPath = Join-Path $SplitDir "dado_prog_common.h"
    $CommonHText = [System.IO.File]::ReadAllText($CommonHPath, $Utf8NoBom)
    $CommonHHash = Get-Sha256Hex32 -Text $CommonHText
    $RtDeclHash = Get-Sha256Hex32 -Text $SplitRt.DeclH
    $UnitDepHash = if ($DeclPchReady) { "pch:" + $DeclPchKey + "|" + $CommonHHash } else { "hdr:" + $RtDeclHash + "|" + $CommonHHash }

    $LinkObjs = New-Object System.Collections.Generic.List[string]
    $PendingJobs = New-Object System.Collections.Generic.List[object]
    $Hits = 0
    $Misses = 0
    $MissSeq = 0

    function Add-CachedUnit {
        param(
            [string]$Prefix,
            [string]$CacheKey,
            [string]$SrcPath,
            [string[]]$CompileArgs,
            [bool]$IsSplitUnit
        )
        $cached = Join-Path $ObjCacheDir ($Prefix + "_" + $CacheKey + $ObjExt)
        if (Test-CacheFile -Path $cached) {
            $script:Hits++
            $LinkObjs.Add($cached)
        } else {
            $script:Misses++
            $tmpObj = Join-Path $ObjCacheDir ("tmp_" + $Prefix + "_" + $CacheKey + "_" + $PID + "_" + $script:MissSeq + $ObjExt)
            $script:MissSeq++
            $lidx = $LinkObjs.Count
            $LinkObjs.Add($cached)
            $PendingJobs.Add(@{
                Args        = ($CompileArgs + @("-c", $SrcPath, "-o", $tmpObj))
                TmpObj      = $tmpObj
                CachedObj   = $cached
                SrcPath     = $SrcPath
                LinkIdx     = $lidx
                IsSplitUnit = $IsSplitUnit
            })
        }
    }

    # 1) Shared runtime object (dado_rt_impl.c)
    $rtKey = Get-Sha256Hex32 -Text ("boot-rt|" + $CcIdHash + "|" + $RtFlagsKey + "|" + $SplitRt.ImplC)
    Add-CachedUnit -Prefix "brt" -CacheKey $rtKey -SrcPath (Join-Path $SplitDir "dado_rt_impl.c") -CompileArgs $RtImplFlags -IsSplitUnit $false

    # 2) cli_host.c (keyed by cli_host.c + dado_extern.h)
    $cliHostText = [System.IO.File]::ReadAllText($CliHostC, $Utf8NoBom)
    $extHText = [System.IO.File]::ReadAllText((Join-Path $RuntimeDir "dado_extern.h"), $Utf8NoBom)
    $cliHostKey = Get-Sha256Hex32 -Text ("boot-ch|" + $CcIdHash + "|" + $BaseFlagsKey + "|" + $extHText + "|" + $cliHostText)
    Add-CachedUnit -Prefix "bch" -CacheKey $cliHostKey -SrcPath $CliHostC -CompileArgs ($BaseFlags + @("-I", $RuntimeDir)) -IsSplitUnit $false

    # 3) embedded_rt.c
    $embText = [System.IO.File]::ReadAllText($EmbeddedRtC, $Utf8NoBom)
    $embKey = Get-Sha256Hex32 -Text ("boot-emb|" + $CcIdHash + "|" + $BaseFlagsKey + "|" + $embText)
    Add-CachedUnit -Prefix "bemb" -CacheKey $embKey -SrcPath $EmbeddedRtC -CompileArgs $BaseFlags -IsSplitUnit $false

    # 4) All split Dado modules + entry_main.c
    foreach ($uname in $SplitManifest.units) {
        $uPath = Join-Path $SplitDir $uname
        $uText = [System.IO.File]::ReadAllText($uPath, $Utf8NoBom)
        $uKey = Get-Sha256Hex32 -Text ("boot-u|" + $CcIdHash + "|" + $UnitFlagsKey + "|" + $UnitDepHash + "|" + $uText)
        $uArgs = $UnitFlags
        if ($DeclPchReady) {
            $uArgs = $uArgs + @("-include-pch", $DeclPchPath)
        }
        $uArgs = $uArgs + @("-I", $SplitDir)
        Add-CachedUnit -Prefix "bu" -CacheKey $uKey -SrcPath $uPath -CompileArgs $uArgs -IsSplitUnit $true
    }

    $TotalObjs = $Hits + $Misses
    $MaxPar = [Math]::Min(16, [Math]::Max(1, [Environment]::ProcessorCount))
    Write-Host ("[3/3] Compiling $OutFile with $Cc (split parallel -j$MaxPar, cache $Hits/$TotalObjs hits, $Misses to compile)...")

    if ($PendingJobs.Count -gt 0) {
        $resList = @(Invoke-ParallelCcJobs -Compiler $Cc -Jobs $PendingJobs.ToArray() -MaxParallel $MaxPar)

        # Self-heal corrupted PCH if any split unit failed under PCH
        $needPchRetry = $false
        if ($DeclPchReady) {
            for ($k = 0; $k -lt $resList.Count; $k++) {
                if (($resList[$k].Code -ne 0) -and $PendingJobs[$k].IsSplitUnit) {
                    $needPchRetry = $true
                    break
                }
            }
        }
        if ($needPchRetry) {
            # A different checkout may already have rebuilt this PCH.
            $PchLock = Enter-BootstrapLock -Path $DeclPchPath
            try {
                $current = Get-Item -LiteralPath $DeclPchPath -ErrorAction SilentlyContinue
                if ($current -and $current.LastWriteTimeUtc.Ticks -eq $PchGeneration) {
                    Remove-Item -LiteralPath $DeclPchPath -Force -ErrorAction SilentlyContinue
                }
            } finally {
                $PchLock.ReleaseMutex()
                $PchLock.Dispose()
            }
            $retryJobs = New-Object System.Collections.Generic.List[object]
            $retryIdx = New-Object System.Collections.Generic.List[int]
            for ($k = 0; $k -lt $resList.Count; $k++) {
                if (($resList[$k].Code -ne 0) -and $PendingJobs[$k].IsSplitUnit) {
                    $j = $PendingJobs[$k]
                    $retryJobs.Add(@{
                        Args = ($UnitFlags + @("-I", $SplitDir, "-c", $j.SrcPath, "-o", $j.TmpObj))
                    })
                    $retryIdx.Add($k)
                }
            }
            if ($retryJobs.Count -gt 0) {
                $rRes = @(Invoke-ParallelCcJobs -Compiler $Cc -Jobs $retryJobs.ToArray() -MaxParallel $MaxPar)
                for ($rk = 0; $rk -lt $rRes.Count; $rk++) {
                    $resList[$retryIdx[$rk]] = $rRes[$rk]
                }
            }
        }

        if ($resList.Count -ne $PendingJobs.Count) {
            throw "Parallel C compilation result count mismatch: got $($resList.Count), expected $($PendingJobs.Count)"
        }
        $firstFail = $null
        for ($k = 0; $k -lt $resList.Count; $k++) {
            $r = $resList[$k]
            $j = $PendingJobs[$k]
            if ($r.Code -ne 0) {
                Remove-Item -LiteralPath $j.TmpObj -Force -ErrorAction SilentlyContinue
                if ($null -eq $firstFail) { $firstFail = "Unit '$($j.SrcPath)' failed (exit $($r.Code)):`n$($r.Stderr)" }
            } else {
                if (-not (Publish-CacheFile -Tmp $j.TmpObj -Dst $j.CachedObj)) {
                    # Could not publish (e.g. transient sharing violation): link the private temp object.
                    $LinkObjs[$j.LinkIdx] = $j.TmpObj
                    $PrivateObjects.Add($j.TmpObj)
                }
            }
        }
        if ($null -ne $firstFail) {
            throw "Parallel C compilation failed: $firstFail"
        }
    }

    $LinkArgs = @()
    if (-not $IsMsvc) { $LinkArgs += "-s" }
    $LinkArgs += $StackFlag
    $LinkArgs += $LinkObjs.ToArray()
    $LinkArgs += @("-o", $StageOut)
    & $Cc @LinkArgs
    if ($LASTEXITCODE -ne 0) {
        throw "C linker '$Cc' failed with exit code $LASTEXITCODE"
    }
    $CacheNote = "; cache=$Hits/$TotalObjs"
} else {
    Write-Host "[3/3] Compiling $OutFile with $Cc (-std=c99 -O2 -Wall -Wextra -Werror)..."
    $CcArgs = @(
        "-std=c99",
        "-O2"
    )
    if (-not $IsMsvc) {
        $CcArgs += "-s"
    }
    $CcArgs += @(
        "-Wall",
        "-Wextra",
        "-Werror",
        "-Wno-unused-function",
        "-Wno-unused-parameter",
        "-DDADO_CLI_RAW_MAIN=1",
        "-DDADO_ENABLE_EXTERN=1",
        $StackFlag,
        "-I", $RuntimeDir,
        $FullCPath,
        $CliHostC,
        $EmbeddedRtC,
        "-o", $StageOut
    )

    & $Cc @CcArgs
    if ($LASTEXITCODE -ne 0) {
        throw "C compiler '$Cc' failed with exit code $LASTEXITCODE"
    }
}

$FinalOut = $OutFile
if ($StageOut -ne $OutFile) {
    try {
        Move-Item -LiteralPath $StageOut -Destination $OutFile -Force
    } catch {
        $FinalOut = $StageOut
        Write-Warning "Could not replace '$OutFile' (file may be in use). New binary written to '$StageOut'. Replace it manually once existing processes exit."
    }
}

$SwCc.Stop()
$SwTotal.Stop()

$Info = Get-Item -LiteralPath $FinalOut
$SizeKB = [Math]::Round($Info.Length / 1024.0, 1)
$SizeMB = [Math]::Round($Info.Length / 1048576.0, 2)
$ModeTag = if ($UseSplitSource) { "from-source-split" } elseif ($FromSource) { "from-source" } else { "cold-start" }
Write-Host ("Built {0} [{1}] ({2} bytes / {3} KB / {4} MB) in {5} ms (gen={6} ms, prep={7} ms, cc={8} ms{9})" -f `
    $FinalOut, $ModeTag, $Info.Length, $SizeKB, $SizeMB, $SwTotal.ElapsedMilliseconds, $SwGen.ElapsedMilliseconds, $SwPrep.ElapsedMilliseconds, $SwCc.ElapsedMilliseconds, $CacheNote)
} finally {
    foreach ($obj in $PrivateObjects) {
        Remove-Item -LiteralPath $obj -Force -ErrorAction SilentlyContinue
    }
    $BuildLock.ReleaseMutex()
    $BuildLock.Dispose()
}
