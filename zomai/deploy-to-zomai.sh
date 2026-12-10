#!/usr/bin/env bash
# deploy-to-zomai.sh — deploy integrasi auto-PR ke repo bot zomop/Zomai.
#
# Yang dilakukan:
#   1. Clone zomop/Zomai ke folder sementara.
#   2. Salin auto-pr.js, auto-pr-staff-log.js, auto-pr-ready.js.
#   3. Commit ke branch baru, push, lalu buka PR.
#   4. (Opsional) MERGE=1 untuk langsung merge PR-nya.
#
# Butuh: git + gh yang sudah login (gh auth login).
#
# Pakai:
#   ./deploy-to-zomai.sh
#   MERGE=1 ./deploy-to-zomai.sh
#   ZOMAI_REPO=zomop/Zomai BRANCH=auto-pr-integration ./deploy-to-zomai.sh

set -euo pipefail

ZOMAI_REPO="${ZOMAI_REPO:-zomop/Zomai}"
BRANCH="${ZOMAI_BRANCH:-auto-pr-integration}"
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
TMP="$(mktemp -d "${TMPDIR:-/tmp}/zomai-deploy.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

command -v gh >/dev/null 2>&1 || { echo "ERROR: gh belum terinstall" >&2; exit 2; }
command -v git >/dev/null 2>&1 || { echo "ERROR: git belum terinstall" >&2; exit 2; }

echo "→ Clone $ZOMAI_REPO"
git clone --quiet "https://github.com/$ZOMAI_REPO.git" "$TMP/zomai"
cd "$TMP/zomai"
git checkout -q -b "$BRANCH"

echo "→ Salin file integrasi"
mkdir -p src/utils
cp "$ROOT_DIR/auto-pr.js" src/utils/auto-pr.js
cp "$SCRIPT_DIR/src/utils/auto-pr-staff-log.js" src/utils/auto-pr-staff-log.js
cp "$SCRIPT_DIR/src/events/auto-pr-ready.js" src/events/auto-pr-ready.js

git add src/utils/auto-pr.js src/utils/auto-pr-staff-log.js src/events/auto-pr-ready.js
git -c user.name="zomop" -c user.email="zomop@users.noreply.github.com" \
  commit -q -m "feat: auto-PR 24/7 + staff log 1 pesan (target zomop/as)"

echo "→ Push branch $BRANCH"
git push -q origin "$BRANCH"

echo "→ Buat PR"
PR_URL="$(gh pr create --repo "$ZOMAI_REPO" --base main --head "$BRANCH" \
  --title "Auto-PR 24/7 + staff log (PR dibuat di zomop/as)" \
  --body "## Apa ini

Bot Zomai jalan \`auto-pr.js\` 24/7, tapi **PR-nya dibuat di repo \`zomop/as\`** (bukan di repo bot).

## Yang ditambahkan

- \`src/utils/auto-pr.js\` — runner auto-PR (tanpa bash/curl/git/gh).
- \`src/utils/auto-pr-staff-log.js\` — kirim **1 pesan** di staff log yang di-edit tiap progress (repo, PR terakhir, merged, gagal, kuota GitHub, uptime, kecepatan, link video YouTube).
- \`src/events/auto-pr-ready.js\` — nyalakan auto-PR setelah bot ready, hanya kalau \`AUTO_PR_ENABLED=true\`.

## Environment variable yang perlu diisi

\`\`\`
AUTO_PR_ENABLED=true
GH_TOKEN=github_pat_xxx
AUTO_PR_REPO=zomop/as
AUTO_PR_RATE_PERCENT=50
AUTO_PR_MAX_PER_HOUR=30
STAFF_LOG_CHANNEL_ID=...          # opsional kalau nama channel bukan staff-log
STAFF_LOG_MESSAGE_ID=...          # opsional, supaya tetap 1 pesan setelah restart
\`\`\`

## Catatan

- PR dibuat di \`zomop/as\`, bukan di repo bot.
- Token GitHub harus punya akses tulis ke \`zomop/as\` (\`Contents: Read & write\`, \`Pull requests: Read & write\`).
- Video YouTube: https://youtu.be/2yJgwwDcgV8?feature=shared")"

echo
echo "✅ PR dibuat: $PR_URL"
echo
echo "Set environment variable di Railway/Render sebelum merge:"
echo "  AUTO_PR_ENABLED=true"
echo "  GH_TOKEN=github_pat_xxx"
echo "  AUTO_PR_REPO=zomop/as"
echo "  AUTO_PR_RATE_PERCENT=50"
echo "  AUTO_PR_MAX_PER_HOUR=30"
echo "  STAFF_LOG_CHANNEL_ID=...      # opsional"
echo "  STAFF_LOG_MESSAGE_ID=...      # opsional"
echo
echo "Kalau mau langsung merge: MERGE=1 ./deploy-to-zomai.sh"

if [ "${MERGE:-0}" = 1 ]; then
  echo "→ Merge PR"
  gh pr merge "$PR_URL" --repo "$ZOMAI_REPO" --merge --delete-branch
fi
