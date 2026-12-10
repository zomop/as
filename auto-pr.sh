#!/usr/bin/env bash
# auto-pr.sh — bikin PR otomatis tanpa batas: ubah file -> buat PR -> merge -> ulangi.
#
# Kenapa tidak konflik:
#   - Setiap iterasi selalu cut branch dari "origin/main" TERBARU.
#   - Kalau tetap konflik (misal main berubah di tengah jalan), script rebase
#     ke main terbaru lalu ambil versi file kita, push force, dan merge ulang.
#
# Pakai:
#   ./auto-pr.sh                   # loop tanpa batas (Ctrl+C untuk berhenti)
#   COUNT=5 ./auto-pr.sh           # hanya 5 PR lalu berhenti
#   DRY_RUN=1 ./auto-pr.sh         # simulasi: tidak push, tidak buat PR
#   REPO=zomop/as FILE=LOG.md ./auto-pr.sh
#   ADMIN=1 ./auto-pr.sh           # paksa merge walau check/review belum lolos
#
# Butuh: git + gh yang sudah login (gh auth login).
# Aman untuk working copy kamu: script memakai clone terpisah di /tmp.

set -euo pipefail

REPO="${REPO:-$(git remote get-url origin 2>/dev/null | sed -E 's#.*github.com[:/]##; s#\.git$##' || true)}"
FILE="${FILE:-AUTO_PR_LOG.md}"
COUNT="${COUNT:-0}"          # 0 = tanpa batas
DRY_RUN="${DRY_RUN:-0}"
ADMIN="${ADMIN:-0}"
SLEEP="${SLEEP:-2}"
BASE_BRANCH="${BASE_BRANCH:-main}"

[ -n "$REPO" ] || { echo "ERROR: set REPO=OWNER/REPO" >&2; exit 2; }
command -v gh >/dev/null 2>&1 || { echo "ERROR: gh belum terinstall" >&2; exit 2; }

TMP="$(mktemp -d "${TMPDIR:-/tmp}/auto-pr.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

echo "Repo  : $REPO"
echo "File  : $FILE"
echo "Jumlah: $([ "$COUNT" = 0 ] && echo 'tanpa batas' || echo "$COUNT")"
echo "Clone : $TMP"
echo

git clone --quiet "https://github.com/$REPO.git" "$TMP/repo"
cd "$TMP/repo"
git config user.name  "${GIT_NAME:-zomop}"
git config user.email "${GIT_EMAIL:-zomop@users.noreply.github.com}"

i=0
while :; do
  i=$((i + 1))
  if [ "$COUNT" != 0 ] && [ "$i" -gt "$COUNT" ]; then break; fi

  # 1) Branch baru dari main terbaru -> tidak akan konflik
  BRANCH="auto/pr-$i-$(date +%s)"
  git fetch --quiet origin "$BASE_BRANCH"
  git checkout --quiet -B "$BRANCH" "origin/$BASE_BRANCH"

  # 2) Buat perubahan file (mulai dari isi main terbaru, lalu tambah baris baru)
  LINE="- Update #$i — $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  git show "origin/$BASE_BRANCH:$FILE" > "$FILE" 2>/dev/null || printf '# Auto PR Log\n\n' > "$FILE"
  printf '%s\n' "$LINE" >> "$FILE"
  git add "$FILE"
  git commit --quiet -m "auto: update #$i"

  if [ "$DRY_RUN" = 1 ]; then
    echo "[DRY-RUN] #$i siap: $(git log -1 --oneline)"
    continue
  fi

  # 3) Push + buat PR (kalau PR untuk branch itu sudah ada, pakai yang ada)
  git push --quiet --force origin "$BRANCH"
  PR_URL="$(gh pr create --repo "$REPO" --base "$BASE_BRANCH" --head "$BRANCH" \
    --title "auto: update #$i" \
    --body "PR otomatis #$i — dibuat $(date -u '+%Y-%m-%d %H:%M:%S') UTC." 2>/dev/null \
    || gh pr list --repo "$REPO" --head "$BRANCH" --state open --json url --jq '.[0].url' 2>/dev/null \
    || true)"

  if [ -z "$PR_URL" ]; then
    echo "[#$i] GAGAL — tidak bisa membuat PR"
    continue
  fi

  # 4) Merge + auto-solve konflik (sampai 3x percobaan)
  ok=0
  for try in 1 2 3; do
    merge_cmd=(gh pr merge "$PR_URL" --repo "$REPO" --merge --delete-branch)
    [ "$ADMIN" = 1 ] && merge_cmd+=(--admin)
    if "${merge_cmd[@]}"; then
      ok=1
      break
    fi

    echo "[#$i] merge belum berhasil (percobaan $try/3) — coba selesaikan konflik..."
    git fetch --quiet origin "$BASE_BRANCH"
    if ! git rebase "origin/$BASE_BRANCH"; then
      # Konflik: ambil versi kita, lalu lanjutkan rebase
      git checkout --theirs -- . >/dev/null 2>&1 || true
      git add -A
      GIT_EDITOR=true git rebase --continue >/dev/null 2>&1 || git rebase --abort
    fi
    git push --quiet --force origin "$BRANCH"
    sleep "$SLEEP"
  done

  if [ "$ok" = 1 ]; then
    echo "[#$i] OK — $PR_URL"
  else
    echo "[#$i] GAGAL — $PR_URL dilewati"
  fi

  git checkout --quiet "$BASE_BRANCH" 2>/dev/null || true
  sleep "$SLEEP"
done

echo "Selesai."
