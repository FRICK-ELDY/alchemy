#!/usr/bin/env bash
# PR 品質衛生チェック（頻出レビュー指摘の CI 機械化）。
#
# 保証する:
#   1. pull_request イベント時、PR 本文の「## architecture/ 更新」欄が正しく記入されていること
#      （更新した / 更新不要の排他選択、更新不要時の理由記載、architecture/ 実差分との整合）
#   2. 変更されたスライス文書（.workspace/roadmap/slices/**/*.md）の frontmatter が
#      必須項目（id / status）を満たし、記述された任意項目（slug / area / depends_on）が
#      構文・非空契約を満たすこと（fail-closed。既存スライスおよび roadmap/README.md 仕様と整合）
#   3. 変更された Cargo.toml / mix.exs が Alchemy Multi-License 階層境界に違反しないこと
#   4. 変更されたソースファイル（.rs / .ex、テスト除外）が新規に 800 行超へ肥大化、
#      または既存 800 行超ファイルへ純増 +50 行超の肥大化を起こしていないこと
#
# 保証しない:
#   - 既存ファイルの未変更部分に対する遡及検査
#   - architecture/ 本文の内容的妥当性（意味的レビューは code-review の責務）
#
# 使い方:
#   BASE_SHA=<sha> HEAD_SHA=<sha> EVENT_NAME=pull_request PR_BODY="..." .scripts/check-pr-hygiene.sh

set -euo pipefail

BASE_SHA="${BASE_SHA:-}"
HEAD_SHA="${HEAD_SHA:-HEAD}"
EVENT_NAME="${EVENT_NAME:-pull_request}"
PR_BODY="${PR_BODY:-}"
MAX_SOURCE_LINES="${MAX_SOURCE_LINES:-800}"
MAX_EXISTING_NET_GROWTH="${MAX_EXISTING_NET_GROWTH:-50}"

errors=0

err() {
  echo "::error::$1"
  errors=$((errors + 1))
}

warn() {
  echo "::warning::$1"
}

if [ -z "$BASE_SHA" ]; then
  err "BASE_SHA が未指定です（fail-closed）"
  exit 1
fi

CHANGED=$(git -c core.quotePath=false diff --no-renames --name-only "${BASE_SHA}...${HEAD_SHA}" 2>/dev/null \
  || git -c core.quotePath=false diff --no-renames --name-only "${BASE_SHA}" "${HEAD_SHA}")

echo "=== PR Hygiene Check ==="
echo "Changed files:"
echo "$CHANGED"

# -----------------------------------------------------------------------------
# 1. PR 本文の architecture/ 更新欄チェック（pull_request のみ）
# -----------------------------------------------------------------------------
check_pr_body_architecture() {
  if [ "$EVENT_NAME" != "pull_request" ]; then
    echo "[skip] architecture/ PR本文チェック（event=${EVENT_NAME}）"
    return 0
  fi

  local body
  body=$(tr -d '\r' <<< "$PR_BODY")

  if ! grep -qE '^##[[:space:]]+architecture/[[:space:]]*更新' <<< "$body"; then
    err "PR 本文に '## architecture/ 更新' セクションがありません（.github/pull_request_template.md 参照）"
    return 0
  fi

  local updated_checked=0
  local not_needed_checked=0
  local not_needed_line=""

  if grep -qE '^[[:space:]]*-[[:space:]]*\[[xX]\][[:space:]]*本[[:space:]]*PR[[:space:]]*で.*architecture/' <<< "$body"; then
    updated_checked=1
  fi
  if not_needed_line=$(grep -m 1 -E '^[[:space:]]*-[[:space:]]*\[[xX]\][[:space:]]*更新不要' <<< "$body"); then
    not_needed_checked=1
  fi

  if [ "$updated_checked" -eq 0 ] && [ "$not_needed_checked" -eq 0 ]; then
    err "PR 本文の '## architecture/ 更新' で「更新した」または「更新不要」にチェックが入っていません"
    return 0
  fi
  if [ "$updated_checked" -eq 1 ] && [ "$not_needed_checked" -eq 1 ]; then
    err "PR 本文の '## architecture/ 更新' で「更新した」と「更新不要」の両方にチェックが入っています"
    return 0
  fi

  local arch_changed=0
  if grep -qE '^\.workspace/0_doc/architecture/' <<< "$CHANGED"; then
    arch_changed=1
  fi

  if [ "$updated_checked" -eq 1 ] && [ "$arch_changed" -eq 0 ]; then
    err "PR 本文は「architecture/ を更新した」にチェックがありますが、.workspace/0_doc/architecture/ 配下の変更がありません"
  fi
  if [ "$not_needed_checked" -eq 1 ] && [ "$arch_changed" -eq 1 ]; then
    err ".workspace/0_doc/architecture/ 配下が変更されていますが、PR 本文が「更新不要」になっています"
  fi

  if [ "$not_needed_checked" -eq 1 ]; then
    # 「理由: ...」または「理由：...」の中身が空でないことを確認（ロケール非依存のため awk を使用）
    local reason=""
    reason=$(awk '{
      idx = index($0, "理由")
      if (idx == 0) { print ""; exit }
      s = substr($0, idx + length("理由"))
      sub(/^[ \t]*(:|：)[ \t]*/, "", s)
      sub(/(）|\))[ \t]*$/, "", s)
      gsub(/^[ \t]+|[ \t]+$/, "", s)
      print s
    }' <<< "$not_needed_line")
    if [ -z "$reason" ]; then
      err "PR 本文の「更新不要（理由: ...）」に具体的な理由が記入されていません"
    fi
  fi
}

# -----------------------------------------------------------------------------
# 2. スライス frontmatter 検証（fail-closed、roadmap/README.md 仕様準拠）
# -----------------------------------------------------------------------------
check_slice_frontmatter() {
  local f="$1"
  [ -f "$f" ] || return 0

  if ! awk '
    function fail(msg) {
      print msg
      failed = 1
      exit 1
    }
    function strip_comment(s) {
      sub(/[[:space:]]+#.*$/, "", s)
      sub(/[[:space:]]+$/, "", s)
      return s
    }
    NR == 1 {
      sub(/\r$/, "")
      if ($0 != "---") fail("先頭行が --- ではありません")
      in_fm = 1
      next
    }
    in_fm {
      sub(/\r$/, "")
      if ($0 == "---") { closed = 1; exit 0 }
      if ($0 ~ /^[[:space:]]*#/ || $0 ~ /^[[:space:]]*$/) next

      if ($0 ~ /^[a-zA-Z0-9_]+[[:space:]]*:/) {
        key = $0
        sub(/[[:space:]]*:.*$/, "", key)
        val = $0
        sub(/^[a-zA-Z0-9_]+[[:space:]]*:[[:space:]]*/, "", val)
        val = strip_comment(val)
        cur_list = ""

        if (key == "id") {
          if (val == "") fail("id が空です")
          has_id = 1
        } else if (key == "slug") {
          if (val == "") fail("slug が空です")
        } else if (key == "status") {
          gsub(/^["\x27]|["\x27]$/, "", val)
          if (val != "planned" && val != "active" && val != "done" && val != "deferred") {
            fail("status が不正です: " val "（planned/active/done/deferred のみ許可）")
          }
          has_status = 1
        } else if (key == "area") {
          has_area_key = 1
          if (val == "") {
            cur_list = "area"
          } else if (val ~ /^\[/) {
            if (val !~ /\]$/) fail("area のフローリストが閉じられていません: " val)
            inner = val
            sub(/^\[[[:space:]]*/, "", inner)
            sub(/[[:space:]]*\]$/, "", inner)
            if (inner == "") fail("area に空配列 [] は指定できません")
            valid_list["area"] = 1
          } else {
            valid_list["area"] = 1
          }
        } else if (key == "depends_on") {
          has_depends_key = 1
          if (val == "") {
            cur_list = "depends_on"
          } else if (val ~ /^\[/) {
            if (val !~ /\]$/) fail("depends_on のフローリストが閉じられていません: " val)
            valid_list["depends_on"] = 1
          } else {
            valid_list["depends_on"] = 1
          }
        }
      } else if ($0 ~ /^[[:space:]]*-[[:space:]]+/) {
        if (cur_list != "") {
          item = $0
          sub(/^[[:space:]]*-[[:space:]]+/, "", item)
          item = strip_comment(item)
          if (item != "") {
            valid_list[cur_list] = 1
          }
        }
      }
      next
    }
    END {
      if (failed) exit 1
      if (!closed) { print "frontmatter が --- で閉じられていません"; exit 1 }
      if (!has_id) { print "id がありません"; exit 1 }
      if (!has_status) { print "status がありません"; exit 1 }
      if (has_area_key && !valid_list["area"]) { print "area が記述されていますが値が空です"; exit 1 }
      if (has_depends_key && !valid_list["depends_on"]) { print "depends_on が記述されていますが値が空です（空は [] を明示してください）"; exit 1 }
    }
  ' "$f"; then
    err "スライス frontmatter 不正: ${f}"
  fi
}

# -----------------------------------------------------------------------------
# 3. ライセンス境界チェック（Cargo.toml / mix.exs）
# -----------------------------------------------------------------------------
check_license_manifest() {
  local f="$1"
  [ -f "$f" ] || return 0

  case "$f" in
    protocol/*Cargo.toml|relay-agent/*Cargo.toml|relay-server/*Cargo.toml|wt-gateway/*Cargo.toml)
      if grep -qE '^\[(workspace\.)?package\]' "$f"; then
        if ! grep -qE '^license[[:space:]]*=[[:space:]]*"Apache-2\.0"|^license\.workspace[[:space:]]*=[[:space:]]*true' "$f"; then
          err "ライセンス境界違反（Apache-2.0 必須）: ${f}"
        fi
      fi
      ;;
    client/*Cargo.toml)
      if grep -qE '^\[(workspace\.)?package\]' "$f"; then
        if ! grep -qE '^license[[:space:]]*=[[:space:]]*"MPL-2\.0"|^license\.workspace[[:space:]]*=[[:space:]]*true' "$f"; then
          err "ライセンス境界違反（MPL-2.0 必須）: ${f}"
        fi
      fi
      ;;
    auth-server/mix.exs|assets-server/mix.exs|world-server/mix.exs|shared/alchemy_*/mix.exs)
      if ! grep -qE 'licenses:[[:space:]]*\["MPL-2\.0"\]' "$f"; then
        err "ライセンス境界違反（MPL-2.0 必須）: ${f}"
      fi
      ;;
  esac
}

# -----------------------------------------------------------------------------
# 4. ソースファイル肥大化ガード（差分ベース）
# -----------------------------------------------------------------------------
check_source_file_size() {
  local f="$1"
  [ -f "$f" ] || return 0

  # テストファイルは対象外
  case "$f" in
    *_test.exs|*/tests.rs|*/tests/*|tests/*)
      return 0
      ;;
  esac

  local new_lines
  new_lines=$(wc -l < "$f" | tr -d '[:space:]')
  if [ "$new_lines" -le "$MAX_SOURCE_LINES" ]; then
    return 0
  fi

  local old_lines=0
  if git cat-file -e "${BASE_SHA}:${f}" 2>/dev/null; then
    old_lines=$(git show "${BASE_SHA}:${f}" | wc -l | tr -d '[:space:]')
  fi

  if [ "$old_lines" -eq 0 ]; then
    err "新規ファイルが上限 ${MAX_SOURCE_LINES} 行を超えています（${new_lines} 行）: ${f} — 保証単位でモジュール分割してください"
  elif [ "$old_lines" -le "$MAX_SOURCE_LINES" ]; then
    err "ファイルが新たに上限 ${MAX_SOURCE_LINES} 行を超えました（${old_lines} → ${new_lines} 行）: ${f} — モジュール分割してください"
  else
    local growth=$((new_lines - old_lines))
    if [ "$growth" -gt "$MAX_EXISTING_NET_GROWTH" ]; then
      err "既存の大型ファイル（${old_lines} 行）がさらに +${growth} 行増加しました（上限 +${MAX_EXISTING_NET_GROWTH} 行）: ${f} — 機能追加前に分割してください"
    elif [ "$growth" -gt 0 ]; then
      warn "既存の大型ファイル（${old_lines} → ${new_lines} 行）に +${growth} 行追加されています: ${f}"
    fi
  fi
}

# -----------------------------------------------------------------------------
# 実行
# -----------------------------------------------------------------------------
check_pr_body_architecture

while IFS= read -r f; do
  [ -z "$f" ] && continue

  case "$f" in
    .workspace/roadmap/slices/*.md|.workspace/roadmap/slices/*/*.md|.workspace/roadmap/slices/*/*/*.md)
      check_slice_frontmatter "$f"
      ;;
  esac

  case "$f" in
    *Cargo.toml|*mix.exs)
      check_license_manifest "$f"
      ;;
  esac

  case "$f" in
    *.rs|*.ex)
      check_source_file_size "$f"
      ;;
  esac
done <<< "$CHANGED"

if [ "$errors" -gt 0 ]; then
  echo "PR hygiene check failed with ${errors} error(s)."
  exit 1
fi

echo "PR hygiene check passed."
