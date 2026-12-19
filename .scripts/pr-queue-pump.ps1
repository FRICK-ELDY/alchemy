<#
.SYNOPSIS
  疑似 Merge Queue: Auto-merge 予約済みで main に追従待ち（BEHIND）の PR を最古 1 件だけ update-branch する（PowerShell 5.1 対応）。

.DESCRIPTION
  背景:
    - 個人リポジトリでは GitHub 公式の Merge Queue が使えないため、Ruleset の
      「Require branches to be up to date before merging」で並列マージの安全性を保っている。
    - また、GitHub Actions の既定 GITHUB_TOKEN で update-branch を行うと pull_request イベント（ci-gate）が
      再発火しない仕様のため、ローカルの gh 認証を使って安全に更新する。

  保証する:
    - 対象は「base=main・open・非 Draft・autoMergeRequest あり・mergeStateStatus=BEHIND・同一リポジトリ（isCrossRepository=false）」の PR のみ
    - 一度に更新するのは取得範囲内で最も番号が小さい（最古の）1 件のみ（複数同時更新による CI 無駄打ちを防ぐ）
    - -DryRun 指定時は一切の更新を行わず、対象 PR のみ表示する

  保証しない:
    - open PR が 100 件を超える場合の 101 件目以降の取得（`gh pr list --limit 100` の範囲のみ対象）
    - コンフリクト（DIRTY）の自動解消は行わない（対象外としてスキップする）
    - Auto-merge 未予約の PR（High Risk の人間承認待ち PR を含む）には一切触れない
    - 常駐ループは行わない（必要時に手動・タイマー・オーケストレータから呼ぶ）

.PARAMETER DryRun
  更新を実行せず、対象 PR の確認のみ行う。

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File .scripts\pr-queue-pump.ps1 -DryRun
  powershell -ExecutionPolicy Bypass -File .scripts\pr-queue-pump.ps1
#>
param(
    [switch]$DryRun
)

$ErrorActionPreference = 'Stop'

# stderr を stdout に混ぜない（PowerShell 5.1 の $ErrorActionPreference='Stop' 下での NativeCommandError と JSON 破損を防ぐ）
$prsLines = & gh pr list --base main --state open --limit 100 --json number,title,isDraft,autoMergeRequest,mergeStateStatus,isCrossRepository
if ($LASTEXITCODE -ne 0) {
    throw "gh pr list が終了コード $LASTEXITCODE で失敗しました。"
}
$prsJson = ($prsLines -join "`n").Trim()
# PowerShell 5.1 では `$json | ConvertFrom-Json` を `@(...)` で包むと配列が二重ラップされるため、
# パイプではなく引数渡しで受けてから展開する。
$prs = if ([string]::IsNullOrWhiteSpace($prsJson)) {
    @()
} else {
    $parsed = ConvertFrom-Json -InputObject $prsJson
    if ($null -eq $parsed) { @() } else { @($parsed) }
}

$candidates = @(
    $prs | Where-Object {
        (-not $_.isDraft) -and
        (-not $_.isCrossRepository) -and
        ($null -ne $_.autoMergeRequest) -and
        ($_.mergeStateStatus -eq 'BEHIND')
    } | Sort-Object number
)

if ($candidates.Count -eq 0) {
    Write-Host '更新対象の BEHIND な Auto-merge PR はありません。'
    exit 0
}

$target = $candidates[0]
Write-Host "対象 PR（最古 1 件 / 候補 $($candidates.Count) 件）: #$($target.number) $($target.title)"

if ($DryRun) {
    Write-Host '[DryRun] gh pr update-branch は実行しません。'
    exit 0
}

& gh pr update-branch $target.number
if ($LASTEXITCODE -ne 0) {
    throw "gh pr update-branch $($target.number) が終了コード $LASTEXITCODE で失敗しました。"
}
Write-Host "PR #$($target.number) のブランチを更新しました（ci-gate 通過後に自動マージされます）。"
