#!/usr/bin/env bash
# PR 品質衛生チェック（頻出レビュー指摘の CI 機械化）。
#
# 保証する:
#   1. pull_request イベント時、PR 本文の「## architecture/ 更新」欄が正しく記入されていること
#      （更新した / 更新不要の排他選択、更新不要時の理由記載、architecture/ 実差分との整合）
#   2. 変更されたスライス文書（.workspace/roadmap/slices/**/*.md）の frontmatter が
#      必須項目（id / status）を満たし、記述された任意項目（slug / area / depends_on / retires）が
#      構文・非空契約を満たすこと（fail-closed。既存スライスおよび roadmap/README.md 仕様と整合）
#   3. 変更された Cargo.toml / mix.exs が Alchemy Multi-License 階層境界に違反しないこと
#   4. 変更されたソースファイル（.rs / .ex、テスト除外）が新規に 500 行超へ肥大化、
#      または既存 500 行超ファイルへ純増 +50 行超の肥大化を起こしていないこと
#   5. 変更された Rust ソースファイル（.rs、テスト除外）で allow(dead_code) を新規追加する場合、
#      直前行に理由コメント（分類: 未結線 / テスト専用 / 公開API ＋ スライス ID）があること。
#      あわせて client/ 配下の allow(dead_code) 総数をログ出力すること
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
MAX_SOURCE_LINES="${MAX_SOURCE_LINES:-500}"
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
        } else if (key == "retires") {
          has_retires_key = 1
          if (val == "") {
            cur_list = "retires"
          } else if (val ~ /^\[/) {
            if (val !~ /\]$/) fail("retires のフローリストが閉じられていません: " val)
            inner = val
            sub(/^\[[[:space:]]*/, "", inner)
            sub(/[[:space:]]*\]$/, "", inner)
            if (inner == "") fail("retires に空配列 [] は指定できません")
            valid_list["retires"] = 1
          } else {
            valid_list["retires"] = 1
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
      if (has_retires_key && !valid_list["retires"]) { print "retires が記述されていますが値が空です"; exit 1 }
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
# 5. 新規 allow(dead_code) の直前行理由チェックと client/ 総数ログ（s-947 / s-959）
# -----------------------------------------------------------------------------
MERGE_BASE=""
RENAME_MAP=""
CURRENT_TMP_FILE=""

cleanup_tmp_file() {
  if [ -n "$CURRENT_TMP_FILE" ]; then
    rm -f "$CURRENT_TMP_FILE"
    CURRENT_TMP_FILE=""
  fi
}
trap cleanup_tmp_file EXIT

init_dead_code_diff_cache() {
  MERGE_BASE=$(git merge-base "${BASE_SHA}" "${HEAD_SHA}" 2>/dev/null || echo "${BASE_SHA}")
  RENAME_MAP=$(git -c core.quotePath=false diff -M --diff-filter=R --name-status "${BASE_SHA}...${HEAD_SHA}" 2>/dev/null \
    || git -c core.quotePath=false diff -M --diff-filter=R --name-status "${BASE_SHA}" "${HEAD_SHA}" 2>/dev/null \
    || true)
}

# 共通の allow(dead_code) 属性スキャナ（check_dead_code_allow / count_dead_code_attrs 共用）。
# - mode="check": 第 1 入力に追加行番号ストリーム（末尾 "__END_ADDED__"）、第 2 入力に対象ファイルを受け取り、
#   理由コメント欠落の属性開始行番号を出力する。
# - mode="count": 対象ファイルを受け取り、allow(...dead_code...) 属性の総数を出力する。
read -r -d '' DEAD_CODE_SCANNER_AWK <<'EOF' || true
  function mask_line(s,    i, n, ch, out, prev1, is_raw_prefix, h, k, matched, j, c) {
    out = ""
    n = length(s)
    i = 1
    while (i <= n) {
      if (st_block_comment > 0) {
        if (i + 1 <= n && substr(s, i, 2) == "/*") {
          st_block_comment++
          out = out " "
          i += 2
          continue
        }
        if (i + 1 <= n && substr(s, i, 2) == "*/") {
          st_block_comment--
          out = out " "
          i += 2
          continue
        }
        i++
        continue
      }

      ch = substr(s, i, 1)

      if (st_in_str) {
        if (ch == "\\") {
          i += 2
          continue
        }
        if (ch == "\"") {
          st_in_str = 0
          out = out "\""
          i++
          continue
        }
        i++
        continue
      }

      if (st_in_raw) {
        if (ch == "\"") {
          matched = 1
          for (k = 1; k <= st_raw_hashes; k++) {
            if (i + k > n || substr(s, i + k, 1) != "#") {
              matched = 0
              break
            }
          }
          if (matched) {
            st_in_raw = 0
            out = out "\""
            i += 1 + st_raw_hashes
            continue
          }
        }
        i++
        continue
      }

      if (i + 1 <= n && substr(s, i, 2) == "//") {
        break
      }

      if (i + 1 <= n && substr(s, i, 2) == "/*") {
        st_block_comment = 1
        out = out " "
        i += 2
        continue
      }

      if (ch == "r") {
        is_raw_prefix = 0
        if (i == 1) {
          is_raw_prefix = 1
        } else {
          prev1 = substr(s, i - 1, 1)
          if (prev1 !~ /[a-zA-Z0-9_]/) {
            is_raw_prefix = 1
          } else if ((prev1 == "b" || prev1 == "c") && (i == 2 || substr(s, i - 2, 1) !~ /[a-zA-Z0-9_]/)) {
            is_raw_prefix = 1
          }
        }
        if (is_raw_prefix) {
          h = 0
          while (i + 1 + h <= n && substr(s, i + 1 + h, 1) == "#") {
            h++
          }
          if (i + 1 + h <= n && substr(s, i + 1 + h, 1) == "\"") {
            st_in_raw = 1
            st_raw_hashes = h
            out = out "\""
            i += 2 + h
            continue
          }
        }
      }

      if (ch == "\"") {
        st_in_str = 1
        out = out "\""
        i++
        continue
      }

      if (ch == "'") {
        if (i + 1 <= n && substr(s, i + 1, 1) == "\\") {
          j = i + 3
          while (j <= n && substr(s, j, 1) != "'") {
            j++
          }
          if (j <= n) {
            out = out "''"
            i = j + 1
            continue
          }
        } else if (i + 2 <= n && substr(s, i + 1, 1) != "'" && substr(s, i + 2, 1) == "'") {
          out = out "''"
          i += 3
          continue
        } else {
          # mawk 等のバイト指向 awk で UTF-8 非 ASCII 1 文字リテラル（2〜4 バイト）を認識する
          j = i + 1
          while (j <= n && j <= i + 4) {
            c = substr(s, j, 1)
            if (c ~ /^[ -~\t]$/) break
            j++
          }
          if (j > i + 1 && j <= n && substr(s, j, 1) == "'") {
            out = out "''"
            i = j + 1
            continue
          }
        }
      }

      out = out ch
      i++
    }
    return out
  }

  function bracket_delta(s,    t, n_open, n_close) {
    t = s
    n_open = gsub(/\[/, "", t)
    t = s
    n_close = gsub(/\]/, "", t)
    return n_open - n_close
  }

  function check_prev_reason(start_line, prev,    has_cat, has_slice) {
    if (start_line <= 1) return 0
    if (prev !~ /^[[:space:]]*\/\//) return 0
    has_cat = (index(prev, "未結線") > 0 || index(prev, "テスト専用") > 0 || index(prev, "公開API") > 0)
    has_slice = (prev ~ /(^|[^a-zA-Z0-9_])(s-[0-9]+|x[0-9a-fA-F][0-9a-fA-F][0-9a-fA-F][0-9a-fA-F])([^a-zA-Z0-9_]|$)/)
    return (has_cat && has_slice)
  }

  function finish_attr() {
    if (attr_text ~ /(^|[^a-zA-Z0-9_])allow[[:space:]]*\(([^)]*[^a-zA-Z0-9_])?dead_code([^a-zA-Z0-9_]|$)/) {
      if (mode == "count") {
        count++
      } else if (attr_dead_added && !check_prev_reason(attr_start, attr_prev_line)) {
        print attr_start
      }
    }
    in_attr = 0
  }

  BEGIN {
    reading_added = (mode == "check") ? 1 : 0
    src_line = 0
    prev_line = ""
    attr_prev_line = ""
    in_attr = 0
    depth = 0
    attr_start = 0
    attr_text = ""
    attr_dead_added = 0
    count = 0
    st_block_comment = 0
    st_in_str = 0
    st_in_raw = 0
    st_raw_hashes = 0
  }

  {
    sub(/\r$/, "")
    if (reading_added) {
      if ($0 == "__END_ADDED__") {
        reading_added = 0
        next
      }
      if ($0 ~ /^[0-9]+$/) {
        added[$0 + 0] = 1
      }
      next
    }

    src_line++
    code = mask_line($0)

    if (!in_attr) {
      if (code ~ /^[[:space:]]*#!?\[/) {
        in_attr = 1
        attr_start = src_line
        attr_prev_line = prev_line
        attr_text = code
        depth = bracket_delta(code)
        attr_dead_added = (mode == "check" && added[src_line] && code ~ /(^|[^a-zA-Z0-9_])dead_code([^a-zA-Z0-9_]|$)/) ? 1 : 0
        if (depth <= 0) {
          finish_attr()
        }
      }
    } else {
      attr_text = attr_text " " code
      depth += bracket_delta(code)
      if (mode == "check" && added[src_line] && code ~ /(^|[^a-zA-Z0-9_])dead_code([^a-zA-Z0-9_]|$)/) {
        attr_dead_added = 1
      }
      if (depth <= 0) {
        finish_attr()
      }
    }

    if (mode == "check") {
      prev_line = $0
    }
  }

  END {
    if (mode == "count") {
      print count
    } else if (mode == "check" && reading_added) {
      exit 1
    }
  }
EOF

emit_added_lines() {
  local f="$1"
  local old_path="$2"
  {
    if [ -n "$old_path" ] && git cat-file -e "${MERGE_BASE}:${old_path}" 2>/dev/null; then
      git -c core.quotePath=false diff --unified=0 --no-color "${MERGE_BASE}:${old_path}" "${HEAD_SHA}:${f}"
    else
      git -c core.quotePath=false diff --unified=0 --no-color "${BASE_SHA}...${HEAD_SHA}" -- "$f" 2>/dev/null \
        || git -c core.quotePath=false diff --unified=0 --no-color "${BASE_SHA}" "${HEAD_SHA}" -- "$f"
    fi
  } | awk '
    /^@@ / {
      if (match($0, /\+[0-9]+/)) {
        lineno = substr($0, RSTART + 1, RLENGTH - 1) + 0
      }
      next
    }
    /^\+\+\+/ { next }
    /^\+/ {
      print lineno
      lineno++
      next
    }
  '
}

check_dead_code_allow() {
  local f="$1"

  # テストファイルは対象外
  case "$f" in
    */tests.rs|*_tests.rs|*/tests/*|tests/*)
      return 0
      ;;
  esac

  # HEAD_SHA に存在しない（削除された）ファイルは対象外
  if ! git cat-file -e "${HEAD_SHA}:${f}" 2>/dev/null; then
    return 0
  fi

  # リネーム移動されたファイルは merge-base 側の移動元との内容差分を比較し、既存 allow(dead_code) の誤検知を防ぐ
  local old_path=""
  if [ -n "$RENAME_MAP" ]; then
    old_path=$(awk -F '\t' -v target="$f" '$3 == target { print $2; exit }' <<< "$RENAME_MAP")
  fi

  # 追加行番号を一時ファイル経由の別ストリームで渡し、大型ファイル新規追加時の MAX_ARG_STRLEN 超過を回避する（fail-closed）
  local added_tmp
  added_tmp=$(mktemp)
  CURRENT_TMP_FILE="$added_tmp"
  if ! emit_added_lines "$f" "$old_path" > "$added_tmp"; then
    cleanup_tmp_file
    err "${f}: 追加行の取得に失敗しました（fail-closed）"
    return 0
  fi
  if [ ! -s "$added_tmp" ]; then
    cleanup_tmp_file
    return 0
  fi
  printf '__END_ADDED__\n' >> "$added_tmp"

  local violations
  if ! violations=$(git show "${HEAD_SHA}:${f}" | awk -v mode="check" "$DEAD_CODE_SCANNER_AWK" "$added_tmp" -); then
    cleanup_tmp_file
    err "${f}: allow(dead_code) 属性スキャンに失敗しました（fail-closed）"
    return 0
  fi
  cleanup_tmp_file

  local lineno
  while IFS= read -r lineno; do
    [ -z "$lineno" ] && continue
    err "${f}:${lineno}: 新規 allow(dead_code) の直前行に理由コメントが必要です（分類: 未結線 / テスト専用 / 公開API ＋ スライス ID、例: // 未結線 (s-947): 理由）"
  done <<< "$violations"
}

count_dead_code_attrs() {
  local scope="$1"
  local files
  files=$(git grep -l 'dead_code' -- "${scope}/*.rs" "${scope}/**/*.rs" 2>/dev/null || true)
  if [ -z "$files" ]; then
    echo "0"
    return 0
  fi

  local total=0
  local f cnt
  while IFS= read -r f; do
    [ -z "$f" ] && continue
    [ -f "$f" ] || continue
    cnt=$(awk -v mode="count" "$DEAD_CODE_SCANNER_AWK" "$f")
    total=$((total + cnt))
  done <<< "$files"

  echo "$total"
}

log_client_dead_code_count() {
  local total app_count
  total=$(count_dead_code_attrs "client")
  app_count=$(count_dead_code_attrs "client/app")
  echo "[info] client/ allow(dead_code) 総数: ${total} 件（うち client/app: ${app_count} 件）"
}

# -----------------------------------------------------------------------------
# 実行
# -----------------------------------------------------------------------------
check_pr_body_architecture
init_dead_code_diff_cache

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

  case "$f" in
    *.rs)
      check_dead_code_allow "$f"
      ;;
  esac
done <<< "$CHANGED"

log_client_dead_code_count

if [ "$errors" -gt 0 ]; then
  echo "PR hygiene check failed with ${errors} error(s)."
  exit 1
fi

echo "PR hygiene check passed."
