<#
.SYNOPSIS
  並列作業用の git worktree を作成・一覧・削除する薄いラッパー（PowerShell 5.1 対応）。

.DESCRIPTION
  保証する:
    - <Name> は英数字始まり・英数字/`.``_``-` のみ許可し、パストラバーサル（`..`・区切り文字）・Windows 予約名・末尾ドット・`.lock` を拒否する
    - `-Branch` / `-BaseRef` は `-` 始まりや不正な ref 名を拒否し、git オプションインジェクションを防ぐ
    - worktree の配置先は、linked worktree 内から実行してもメインリポジトリ基準の `<MainRepoRoot>\..\alchemy-wt\<Name>`（`-WorktreeRoot` で変更可）に統一する
    - new: `-BaseRef` が `origin/<branch>` 形式のときは `git fetch origin -- <branch>` を実行してから起点 ref で新規ブランチ＋worktree を作成する。既存フォルダ／既存ブランチがある場合は上書きせず失敗する
    - rm: 削除前にその worktree がチェックアウトしている実ブランチを確認し、既定では `git worktree remove`（未コミット変更があれば拒否）と実ブランチに対する `git branch -d`（未マージなら拒否）のみを実行する。無関係なブランチや未コミット変更を勝手に消さない

  保証しない:
    - `.env` 等の `.gitignore` 対象ファイルのコピーは行わない
    - スライスの status / area 競合判定は行わない（`.scripts/slice-queue.ps1` の責務）
    - リモートブランチの削除は行わない

.PARAMETER Action
  new  : 新規 worktree とブランチを作成
  list : 現在の worktree 一覧を表示
  rm   : worktree を削除し、その worktree に紐づいていたブランチを安全削除（`git branch -d`）

.PARAMETER Name
  worktree の識別子（例: `s-701`）。`new` / `rm` で必須。

.PARAMETER Branch
  ブランチ名（`new` の省略時は `feat/<Name>`。`rm` で指定した場合は実ブランチと一致するときのみ削除）。

.PARAMETER BaseRef
  `new` の起点 ref（既定: `origin/main`）。`origin/<branch>` 形式のときのみ事前に `git fetch` する。

.PARAMETER WorktreeRoot
  worktree を並べる親ディレクトリ（既定: メインリポジトリの 1 つ上の `alchemy-wt`）。

.PARAMETER Force
  `rm` 時のみ有効。未コミット変更がある worktree も強制削除する（`git worktree remove --force`）。ブランチ削除は安全側（`-d`）のまま。

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File .scripts\wt.ps1 new s-701
  powershell -ExecutionPolicy Bypass -File .scripts\wt.ps1 list
  powershell -ExecutionPolicy Bypass -File .scripts\wt.ps1 rm s-701
#>
param(
    [Parameter(Mandatory = $true, Position = 0)]
    [ValidateSet('new', 'list', 'rm')]
    [string]$Action,

    [Parameter(Position = 1)]
    [string]$Name = '',

    [string]$Branch = '',
    [string]$BaseRef = 'origin/main',
    [string]$WorktreeRoot = '',
    [switch]$Force
)

$ErrorActionPreference = 'Stop'

function Invoke-Git {
    param([string[]]$ArgsList)
    & git @ArgsList
    if ($LASTEXITCODE -ne 0) {
        throw "git $($ArgsList -join ' ') が終了コード $LASTEXITCODE で失敗しました。"
    }
}

# PowerShell 5.1 では $ErrorActionPreference='Stop' 下で stderr を 2>$null すると NativeCommandError になるため、
# 終了コードで判定する問い合わせ系 git コマンドは一時的に Continue に落として実行する。
function Invoke-GitQuery {
    param([string[]]$ArgsList)
    $prev = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        $out = & git @ArgsList 2>$null
        $code = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $prev
    }
    return [pscustomobject]@{ ExitCode = $code; Output = ($out -join "`n").Trim() }
}

if ($Force -and $Action -ne 'rm') {
    throw '-Force は rm でのみ指定できます。'
}

# linked worktree 内から実行してもメインリポジトリのルートを基準にする
$commonDirRes = Invoke-GitQuery @('rev-parse', '--git-common-dir')
if ($commonDirRes.ExitCode -ne 0 -or [string]::IsNullOrWhiteSpace($commonDirRes.Output)) {
    throw 'Git リポジトリ内で実行してください。'
}
$commonDirRaw = $commonDirRes.Output
$commonDirFull = if ([System.IO.Path]::IsPathRooted($commonDirRaw)) {
    (Resolve-Path -LiteralPath $commonDirRaw).Path
} else {
    (Resolve-Path -LiteralPath (Join-Path (Get-Location).Path $commonDirRaw)).Path
}
$mainRepoRoot = Split-Path -Parent $commonDirFull

if ([string]::IsNullOrWhiteSpace($WorktreeRoot)) {
    $parentDir = Split-Path -Parent $mainRepoRoot
    $WorktreeRoot = Join-Path $parentDir 'alchemy-wt'
} elseif (-not [System.IO.Path]::IsPathRooted($WorktreeRoot)) {
    $WorktreeRoot = [System.IO.Path]::GetFullPath((Join-Path (Get-Location).Path $WorktreeRoot))
}

if ($Action -eq 'list') {
    Invoke-Git @('worktree', 'list')
    exit 0
}

# new / rm 共通の Name 検証（パストラバーサル・Windows 予約名・末尾ドット・.lock 防止）
if ([string]::IsNullOrWhiteSpace($Name) `
        -or $Name -notmatch '^[A-Za-z0-9][A-Za-z0-9._-]*\z' `
        -or $Name.Contains('..') `
        -or $Name.EndsWith('.') `
        -or $Name.EndsWith('.lock') `
        -or $Name -match '^(?i)(CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9])(\.|\z)') {
    throw "Name が不正です（英数字始まり・英数字/._- のみ、..・末尾ドット・.lock・Windows 予約名不可）: '$Name'"
}

function Assert-ValidBranchName([string]$b) {
    if ([string]::IsNullOrWhiteSpace($b) -or $b.StartsWith('-')) {
        throw "ブランチ名が不正です: '$b'"
    }
    $chk = Invoke-GitQuery @('check-ref-format', '--branch', $b)
    if ($chk.ExitCode -ne 0) {
        throw "git ブランチ名として不正です: '$b'"
    }
}

$targetPath = Join-Path $WorktreeRoot $Name

switch ($Action) {
    'new' {
        $targetBranch = if ([string]::IsNullOrWhiteSpace($Branch)) { "feat/$Name" } else { $Branch.Trim() }
        Assert-ValidBranchName $targetBranch

        $baseTrimmed = $BaseRef.Trim()
        if ([string]::IsNullOrWhiteSpace($baseTrimmed) -or $baseTrimmed.StartsWith('-') -or $baseTrimmed -match '\s') {
            throw "BaseRef が不正です: '$BaseRef'"
        }
        $refChk = Invoke-GitQuery @('check-ref-format', '--allow-onelevel', $baseTrimmed)
        if ($refChk.ExitCode -ne 0) {
            throw "BaseRef が git ref として不正です: '$BaseRef'"
        }

        if (Test-Path -LiteralPath $targetPath) {
            throw "作成先ディレクトリが既に存在します: $targetPath"
        }
        $existsBranch = Invoke-GitQuery @('show-ref', '--verify', '--quiet', "refs/heads/$targetBranch")
        if ($existsBranch.ExitCode -eq 0) {
            throw "ローカルブランチが既に存在します: $targetBranch"
        }

        if (-not (Test-Path -LiteralPath $WorktreeRoot)) {
            [System.IO.Directory]::CreateDirectory($WorktreeRoot) | Out-Null
        }

        if ($baseTrimmed -match '^origin/(.+)\z') {
            $remoteBranch = $matches[1]
            Assert-ValidBranchName $remoteBranch
            Write-Host "Fetching origin/$remoteBranch ..."
            Invoke-Git @('fetch', 'origin', '--', $remoteBranch)
        }

        Write-Host "Creating worktree: $targetPath (branch: $targetBranch, base: $baseTrimmed)"
        Invoke-Git @('worktree', 'add', '-b', $targetBranch, '--', $targetPath, $baseTrimmed)
        Write-Host ''
        Write-Host "作成完了: $targetPath"
        Write-Host '次の操作: Cursor で上記フォルダを開いて作業してください。'
    }
    'rm' {
        if (-not (Test-Path -LiteralPath $targetPath)) {
            throw "worktree ディレクトリが見つかりません: $targetPath"
        }

        # 削除前に、この worktree に実際にチェックアウトされているブランチを確認する
        $actualBranchRes = Invoke-GitQuery @('-C', $targetPath, 'symbolic-ref', '--quiet', '--short', 'HEAD')
        $actualBranch = if ($actualBranchRes.ExitCode -eq 0) { $actualBranchRes.Output } else { '' }

        $branchToDelete = ''
        if (-not [string]::IsNullOrWhiteSpace($Branch)) {
            $requestedBranch = $Branch.Trim()
            Assert-ValidBranchName $requestedBranch
            if ($actualBranch -ne $requestedBranch) {
                throw "指定ブランチ '$requestedBranch' は worktree の実ブランチ '$actualBranch' と一致しません。誤削除を防ぐため中断しました。"
            }
            $branchToDelete = $requestedBranch
        } elseif (-not [string]::IsNullOrWhiteSpace($actualBranch)) {
            $branchToDelete = $actualBranch
        }

        $rmArgs = @('worktree', 'remove')
        if ($Force) { $rmArgs += '--force' }
        $rmArgs += '--'
        $rmArgs += $targetPath

        Write-Host "Removing worktree: $targetPath"
        Invoke-Git $rmArgs

        if (-not [string]::IsNullOrWhiteSpace($branchToDelete)) {
            $existsBranch = Invoke-GitQuery @('show-ref', '--verify', '--quiet', "refs/heads/$branchToDelete")
            if ($existsBranch.ExitCode -eq 0) {
                $delRes = Invoke-GitQuery @('branch', '-d', '--', $branchToDelete)
                if ($delRes.ExitCode -ne 0) {
                    Write-Warning "ブランチ '$branchToDelete' は未マージ（または squash マージ済みで git が判定不可）のため削除しませんでした。不要なら手動で 'git branch -D -- $branchToDelete' を実行してください。"
                } else {
                    Write-Host $delRes.Output
                }
            }
        }
        Write-Host "削除完了: $targetPath"
    }
}
