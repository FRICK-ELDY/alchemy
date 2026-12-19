<#
.SYNOPSIS
  roadmap スライスの frontmatter を読み、一覧と「今流してよいスライス」を出す（読み取り専用）。

.DESCRIPTION
  保証する:
    - .workspace/roadmap/slices 配下の *.md について frontmatter（id / status / area / depends_on）のみを読む
    - 解釈できない値（構文崩れ・空の id・閉じていない配列記法など）は「解釈不可」として扱い、ready では保留する（fail-closed）
    - ready: status=planned かつ以下をすべて満たすものを先頭（id 昇順）から最大 -Max 件選ぶ
        * depends_on が解析可能で、すべて存在し status=done
        * area が解析可能で空でない
        * status=active / in_progress のスライス、および既に選んだスライスと area が重ならない
        * 使用中スライスの area が解析不可・未指定の場合は、競合を判定できないため全件保留
    - ファイルは一切変更しない

  保証しない:
    - 本文・Issue・PR・CI の状態は見ない
    - 優先順位は id の昇順のみ。ビジネス上の重要度は反映しない
    - 依存の循環・area の意味的な衝突（同じ層を別の言い方で書いている等）は検出しない
    - YAML の完全な仕様（アンカー・複数行スカラー等）は扱わない。扱えない記法は解釈不可になる

.PARAMETER Mode
  list  : planned / active の一覧（既定）
  ready : 今すぐ並列に流してよいスライス候補
  stats : frontmatter の集計（status の分布・解析不可の件数）

.PARAMETER Max
  ready モードで選ぶ最大件数（既定 3）

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File .scripts\slice-queue.ps1 -Mode ready
  # 候補が出たら .scripts\wt.ps1 new <id> で並列用 worktree を作成できる
#>
param(
    [ValidateSet('list', 'ready', 'stats')]
    [string]$Mode = 'list',
    [int]$Max = 3,
    [string]$Root = (Join-Path $PSScriptRoot '..\.workspace\roadmap\slices')
)

$ErrorActionPreference = 'Stop'

# README 定義の status 語彙。in_progress は旧表記として active と同扱いにする。
$knownStatuses = @('planned', 'active', 'in_progress', 'done', 'deferred')
$busyStatuses = @('active', 'in_progress')

$RootFull = (Resolve-Path -LiteralPath $Root).Path.TrimEnd('\', '/')

# 値の前後の引用符・インラインコメント（" # ..."）を取り除く
function Clean-Scalar([string]$value) {
    $v = ($value -replace '\s+#.*$', '').Trim()
    return $v.Trim('"', "'")
}

# frontmatter 上の値を依存・area の配列へ変換する。
# 戻り値: 配列（1 件以上）または $null（解釈不可・空）。
# 注意: 空配列を素で return すると PowerShell が $null に展開するため、, で包んで返す。
function ConvertTo-List($value) {
    # キーはあるが値・要素が無い（`depends_on:` だけ等）は曖昧なので解釈不可
    if ($null -eq $value) { return $null }
    if ($value -is [array]) {
        $items = @($value | ForEach-Object { Clean-Scalar ([string]$_) } | Where-Object { $_ -ne '' })
        if ($items.Count -eq 0) { return $null }
    } else {
        $v = Clean-Scalar ([string]$value)
        if ($v -eq '') { return $null }
        if ($v -match '^\[(.*)\]$') {
            # `[]` は「要素なし」という有効な値
            $items = @($matches[1].Split(',') | ForEach-Object { Clean-Scalar $_ } | Where-Object { $_ -ne '' })
        } else {
            $items = @($v)
        }
    }
    # 括弧が残る要素（ネスト配列・閉じ忘れ・ブロック要素内の [x]）は構文崩れとして解釈不可
    if (@($items | Where-Object { $_ -match '[\[\]{}]' }).Count -gt 0) { return $null }
    return ,$items
}

# frontmatter を読んでオブジェクトにする。閉じ `---` が無い・id が解釈不可等は $null。
function Read-SliceFrontmatter([System.IO.FileInfo]$file) {
    $lines = Get-Content -LiteralPath $file.FullName -Encoding UTF8
    if ($lines.Count -lt 2 -or $lines[0].Trim() -ne '---') { return $null }

    $fm = @{}
    $blockKey = $null
    $blockItems = @()
    $closed = $false

    for ($i = 1; $i -lt $lines.Count; $i++) {
        $line = $lines[$i]
        if ($line.Trim() -eq '---') { $closed = $true; break }

        # 空行・コメント行はブロックリストの途中でも無視する
        if ($line.Trim() -eq '' -or $line.TrimStart().StartsWith('#')) { continue }

        # ブロックリストの要素（"- s-701" / "  - s-701" 形式）
        if ($null -ne $blockKey -and $line -match '^\s*-\s*(.*)$') {
            $blockItems += (Clean-Scalar $matches[1])
            continue
        }

        # 直前のブロックを確定する。要素が 1 つも無ければ解釈不可（$null）として記録する
        if ($null -ne $blockKey) {
            if ($blockItems.Count -eq 0) { $fm[$blockKey] = $null } else { $fm[$blockKey] = $blockItems }
            $blockKey = $null
            $blockItems = @()
        }

        if ($line -match '^([A-Za-z_][\w-]*):\s*(.*)$') {
            $key = $matches[1]
            $raw = $matches[2]
            if ((Clean-Scalar $raw) -eq '') {
                # 値が同じ行に無い → 後続のブロックリストを待つ
                $blockKey = $key
                $blockItems = @()
            } else {
                $fm[$key] = $raw
            }
        }
    }
    if ($null -ne $blockKey) {
        if ($blockItems.Count -eq 0) { $fm[$blockKey] = $null } else { $fm[$blockKey] = $blockItems }
    }
    if (-not $closed -or -not $fm.ContainsKey('id')) { return $null }

    $id = Clean-Scalar ([string]$fm['id'])
    if ($id -eq '') { return $null }

    # キーが無い depends_on / area は空（依存なし・area なし）。キーがあるのに解釈できない場合は解釈不可。
    # 注意: if 式の出力経由だと空配列が $null に展開されるため、関数の戻り値は直接代入する
    $dependsRaw = @()
    if ($fm.ContainsKey('depends_on')) { $dependsRaw = ConvertTo-List $fm['depends_on'] }
    $areaRaw = @()
    if ($fm.ContainsKey('area')) { $areaRaw = ConvertTo-List $fm['area'] }
    $dependsValid = $null -ne $dependsRaw
    $areaValid = $null -ne $areaRaw

    [pscustomobject]@{
        Id             = $id
        Slug           = if ($fm.ContainsKey('slug')) { Clean-Scalar ([string]$fm['slug']) } else { '' }
        Status         = if ($fm.ContainsKey('status')) { Clean-Scalar ([string]$fm['status']) } else { '' }
        Area           = if ($areaValid) { @($areaRaw) } else { @() }
        AreaValid      = $areaValid
        DependsOn      = if ($dependsValid) { @($dependsRaw) } else { @() }
        DependsOnValid = $dependsValid
        Path           = $file.FullName.Substring($RootFull.Length + 1)
    }
}

$files = Get-ChildItem -LiteralPath $RootFull -Recurse -Filter '*.md' -File
$parsed = @()
$failed = @()
foreach ($f in $files) {
    $s = Read-SliceFrontmatter $f
    if ($null -eq $s) { $failed += $f.FullName } else { $parsed += $s }
}

# 同じ id が複数ある場合は ready 判定から外す（誤着火防止）
$dupIds = @($parsed | Group-Object Id | Where-Object { $_.Count -gt 1 } | ForEach-Object { $_.Name })
$byId = @{}
foreach ($s in $parsed) {
    if ($dupIds -notcontains $s.Id) { $byId[$s.Id] = $s }
}

switch ($Mode) {
    'stats' {
        Write-Host "解析対象: $($files.Count) 件 / frontmatter 解析成功: $($parsed.Count) 件 / 解析不可（frontmatter 無し・id 欠落等）: $($failed.Count) 件"
        Write-Host '--- status の分布（解析成功分）---'
        $parsed | Group-Object Status | Sort-Object Count -Descending | Format-Table @{n = 'status'; e = { $_.Name } }, Count -AutoSize
        $unknown = @($parsed | Where-Object { $_.Status -notin $knownStatuses })
        if ($unknown.Count -gt 0) {
            Write-Host "想定外の status: $($unknown.Count) 件（README 定義: planned / active / done / deferred）"
            $unknown | Format-Table Id, Status, Path -AutoSize
        }
        $badDeps = @($parsed | Where-Object { -not $_.DependsOnValid })
        if ($badDeps.Count -gt 0) {
            Write-Host "depends_on を解釈できないスライス: $($badDeps.Count) 件（ready では保留）"
            $badDeps | Format-Table Id, Path -AutoSize
        }
        $badArea = @($parsed | Where-Object { -not $_.AreaValid })
        if ($badArea.Count -gt 0) {
            Write-Host "area を解釈できないスライス: $($badArea.Count) 件（ready では保留）"
            $badArea | Format-Table Id, Path -AutoSize
        }
        if ($dupIds.Count -gt 0) { Write-Host "重複 id: $($dupIds -join ', ')" }
        if ($failed.Count -gt 0) {
            Write-Host "解析不可の例（先頭 5 件）:"
            $failed | Select-Object -First 5 | ForEach-Object { Write-Host "  $_" }
        }
    }
    'list' {
        $parsed | Where-Object { $_.Status -in @('planned', 'active', 'in_progress') } |
            Sort-Object Id |
            Format-Table @{n = 'status'; e = { $_.Status } }, Id, Slug, @{n = 'area'; e = { $_.Area -join ', ' } } -AutoSize
    }
    'ready' {
        # 使用中（active / in_progress）の area を占有扱いにする。
        # area が未指定・解釈不可の使用中は競合を判定できないので全件保留する（fail-closed）。
        $busy = @{}
        $busyUnknown = $false
        foreach ($s in ($parsed | Where-Object { $_.Status -in $busyStatuses })) {
            if (-not $s.AreaValid) {
                $busyUnknown = $true
                Write-Warning "使用中（$($s.Status)）の $($s.Id) は area を解釈できないため、全スライスを保留します。"
                continue
            }
            if ($s.Area.Count -eq 0) {
                $busyUnknown = $true
                Write-Warning "使用中（$($s.Status)）の $($s.Id) は area が未指定のため、競合判定できないので全件保留します。"
                continue
            }
            foreach ($a in $s.Area) { $busy[$a] = $true }
        }

        $picked = @()
        $blocked = @()
        foreach ($s in ($parsed | Where-Object { $_.Status -eq 'planned' } | Sort-Object Id)) {
            $reason = $null
            if ($dupIds -contains $s.Id) {
                $reason = '重複 id'
            } elseif ($busyUnknown) {
                $reason = '使用中スライスの area を解釈できない（競合判定不可）'
            } elseif (-not $s.DependsOnValid) {
                $reason = 'depends_on を解釈できない'
            } elseif (-not $s.AreaValid) {
                $reason = 'area を解釈できない'
            } elseif ($s.Area.Count -eq 0) {
                $reason = 'area 未指定'
            } else {
                # 依存先が解析できない（frontmatter 無しの旧形式を含む）場合は未完了扱い（安全側）
                $pending = @($s.DependsOn | Where-Object { -not $byId.ContainsKey($_) -or $byId[$_].Status -ne 'done' })
                if ($pending.Count -gt 0) { $reason = "依存未完了または解析不可: $($pending -join ', ')" }
            }
            if ($null -ne $reason) {
                $blocked += [pscustomobject]@{ Id = $s.Id; Reason = $reason }
                continue
            }

            $overlap = @($s.Area | Where-Object { $busy.ContainsKey($_) })
            if ($overlap.Count -gt 0) {
                $blocked += [pscustomobject]@{ Id = $s.Id; Reason = "area 競合: $($overlap -join ', ')" }
                continue
            }

            if ($picked.Count -lt $Max) {
                $picked += $s
                foreach ($a in $s.Area) { $busy[$a] = $true }
            } else {
                $blocked += [pscustomobject]@{ Id = $s.Id; Reason = "上限超過（-Max $Max）" }
            }
        }

        if ($picked.Count -eq 0) {
            Write-Host '今すぐ流せるスライスはありません。'
        } else {
            Write-Host "並列に流せる候補（最大 $Max 件）:"
            $picked | Format-Table Id, Slug, @{n = 'area'; e = { $_.Area -join ', ' } } -AutoSize
        }
        Write-Host ''
        Write-Host "保留（planned のうち選ばれなかったもの）: $($blocked.Count) 件"
        $blocked | Format-Table Id, Reason -AutoSize
    }
}
