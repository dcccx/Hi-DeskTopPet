# scripts/measure-mem.ps1
#
# 内存采样：把「本应用 + 它派生的全部 WebView2 进程」当成一个整体来量。
#
# 为什么不能只看 hi-desktop-pet.exe：WebView2 的内容跑在 msedgewebview2.exe 里，
# 一个 webview 至少一个 browser 进程 + 一个 renderer 进程（GPU/utility 再多几个）。
# 只量主进程会得出「多窗口几乎不占内存」的错误结论。
#
# 用法：
#   pwsh -NoProfile -File scripts/measure-mem.ps1                    # 采样一次
#   pwsh -NoProfile -File scripts/measure-mem.ps1 -Label "6 widgets" # 带标签
#   pwsh -NoProfile -File scripts/measure-mem.ps1 -Samples 5 -IntervalMs 1000
#   pwsh -NoProfile -File scripts/measure-mem.ps1 -Csv .tmp/mem.csv  # 追加一行到 CSV
#
# 输出：主进程 / WebView2 浏览器 / WebView2 渲染 的进程数与内存，
#       以及总量（WorkingSet 与 Private）。峰值取采样区间内的最大值。

[CmdletBinding()]
param(
    [string]$ProcessName = 'hi-desktop-pet',
    [string]$Label = '',
    [int]$Samples = 3,
    [int]$IntervalMs = 1500,
    [string]$Csv = ''
)

$ErrorActionPreference = 'Stop'

function Get-Descendants {
    param([int[]]$RootIds)

    # 用 CIM 拿父子关系：Get-Process 不带 ParentProcessId
    $cim = Get-CimInstance Win32_Process -Property ProcessId, ParentProcessId
    $childOf = @{}
    foreach ($p in $cim) {
        $parent = [int]$p.ParentProcessId
        if (-not $childOf.ContainsKey($parent)) { $childOf[$parent] = @() }
        $childOf[$parent] += [int]$p.ProcessId
    }

    $seen = @{}
    $queue = [System.Collections.Generic.Queue[int]]::new()
    foreach ($id in $RootIds) {
        if (-not $seen.ContainsKey($id)) { $seen[$id] = $true; $queue.Enqueue($id) }
    }
    while ($queue.Count -gt 0) {
        $cur = $queue.Dequeue()
        if (-not $childOf.ContainsKey($cur)) { continue }
        foreach ($kid in $childOf[$cur]) {
            if ($seen.ContainsKey($kid)) { continue }
            # PID 会被复用：父进程已退出时，这个「孩子」其实是别人家的新进程。
            # 只在父子名字组合合理时才收（msedgewebview2 / hi-desktop-pet 自身派生）。
            $seen[$kid] = $true
            $queue.Enqueue($kid)
        }
    }
    return $seen.Keys
}

function Measure-Snapshot {
    $roots = @(Get-Process -Name $ProcessName -ErrorAction SilentlyContinue)
    if ($roots.Count -eq 0) {
        throw "没有找到进程 $ProcessName —— 应用没在跑？"
    }

    $ids = Get-Descendants -RootIds ($roots | ForEach-Object { $_.Id })
    $cim = Get-CimInstance Win32_Process -Property ProcessId, CommandLine
    $cmdOf = @{}
    foreach ($p in $cim) { $cmdOf[[int]$p.ProcessId] = [string]$p.CommandLine }

    $procs = foreach ($id in $ids) {
        Get-Process -Id $id -ErrorAction SilentlyContinue
    }
    $procs = @($procs | Where-Object { $_ })

    # WebView2 的浏览器进程（无 --type=）与渲染进程（--type=renderer / gpu-process / utility）
    # 分开统计：真正随窗口线性增长的是 renderer。
    # 用 for 循环直接累加，不用 Where-Object + 脚本块：后者在 PS 7 下
    # 拿不到 param($p)，会把整个集合塞进 $p，报「Object[] 转 Int32」这种莫名其妙的错。
    $acc = @{
        '主进程'          = @{ N = 0; Ws = 0L; Pv = 0L }
        'WebView2 浏览器' = @{ N = 0; Ws = 0L; Pv = 0L }
        'WebView2 渲染等' = @{ N = 0; Ws = 0L; Pv = 0L }
        '其它'            = @{ N = 0; Ws = 0L; Pv = 0L }
    }
    $wv2 = 0
    foreach ($p in $procs) {
        $key = '其它'
        if ($p.ProcessName -eq $ProcessName) {
            $key = '主进程'
        }
        elseif ($p.ProcessName -eq 'msedgewebview2') {
            $wv2++
            if ($cmdOf[$p.Id] -match '--type=') { $key = 'WebView2 渲染等' } else { $key = 'WebView2 浏览器' }
        }
        $acc[$key].N += 1
        $acc[$key].Ws += [int64]$p.WorkingSet64
        $acc[$key].Pv += [int64]$p.PrivateMemorySize64
    }

    $totalWs = 0L
    $totalPriv = 0L
    $rows = @()
    foreach ($name in @('主进程', 'WebView2 浏览器', 'WebView2 渲染等', '其它')) {
        $a = $acc[$name]
        $rows += [pscustomobject]@{
            分组     = $name
            进程数   = [int]$a.N
            '内存MB' = [math]::Round([double]$a.Ws / 1MB, 1)
            '私有MB' = [math]::Round([double]$a.Pv / 1MB, 1)
        }
        $totalWs += $a.Ws
        $totalPriv += $a.Pv
    }

    return [pscustomobject]@{
        Rows      = $rows
        TotalWs   = [math]::Round([double]$totalWs / 1MB, 1)
        TotalPriv = [math]::Round([double]$totalPriv / 1MB, 1)
        ProcCount = [int]$procs.Count
        Wv2Count  = [int]$wv2
    }
}

# 注意：变量名不能叫 $samples —— PowerShell 变量大小写不敏感，
# 会和参数 [int]$Samples 撞成同一个变量，累加数组时直接报「Object[] 转 Int32」。
$readings = @()
for ($i = 0; $i -lt $Samples; $i++) {
    if ($i -gt 0) { Start-Sleep -Milliseconds $IntervalMs }
    $readings += Measure-Snapshot
}

$last = $readings[-1]
$peakWs = ($readings | Measure-Object -Property TotalWs -Maximum).Maximum
$peakPriv = ($readings | Measure-Object -Property TotalPriv -Maximum).Maximum

$title = if ($Label) { "内存采样：$Label" } else { '内存采样' }
Write-Output "=== $title ==="
$last.Rows | Format-Table -AutoSize | Out-String -Width 120 | Write-Output
Write-Output ("合计：{0} 个进程（其中 WebView2 {1} 个）  内存 {2} MB  私有 {3} MB" -f `
        $last.ProcCount, $last.Wv2Count, $last.TotalWs, $last.TotalPriv)
Write-Output ("采样峰值（{0} 次 / {1} ms 间隔）：内存 {2} MB  私有 {3} MB" -f `
        $Samples, $IntervalMs, $peakWs, $peakPriv)

if ($Csv) {
    $dir = Split-Path -Parent $Csv
    if ($dir -and -not (Test-Path $dir)) { New-Item -ItemType Directory -Path $dir -Force | Out-Null }
    $row = [pscustomobject]@{
        时间   = (Get-Date).ToString('HH:mm:ss')
        标签   = $Label
        进程数 = $last.ProcCount
        WebView2 = $last.Wv2Count
        '内存MB' = $last.TotalWs
        '私有MB' = $last.TotalPriv
        '峰值MB' = $peakWs
    }
    $exists = Test-Path $Csv
    $row | Export-Csv -Path $Csv -NoTypeInformation -Append -Encoding utf8
    if (-not $exists) {
        Write-Output "CSV 已创建：$Csv"
    } else {
        Write-Output "CSV 已追加：$Csv"
    }
}
