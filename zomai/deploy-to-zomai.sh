#!/usr/bin/env bash
# deploy-to-zomai.sh — pasang sisi bot dari integrasi auto-PR (zomop/as → Zomai).
#
# Yang dilakukan:
#   1. Clone zomop/Zomai ke folder sementara.
#   2. Salin 3 file:
#        api/auto-pr-status.js            (endpoint yang terima progress)
#        src/utils/auto-pr-staff-log.js   (render + edit 1 pesan staff log)
#        src/events/auto-pr-ready.js      (status awal saat bot online)
#   3. Commit ke branch baru, push, lalu buka PR.
#   4. (Opsional) MERGE=1 untuk langsung merge PR-nya.
#
# Setelah merge, Vercel otomatis deploy produksi. Jangan lupa env
# AUTO_PR_STATUS_KEY (sama dengan yang ada di .github/workflows/auto-pr.yml).
#
# Butuh: git + gh yang sudah login.
#
# Pakai:
#   ./deploy-to-zomai.sh
#   MERGE=1 ./deploy-to-zomai.sh
#   ZOMAI_REPO=zomop/Zomai ZOMAI_BRANCH=auto-pr-integration ./deploy-to-zomai.sh

set -euo pipefail

ZOMAI_REPO="${ZOMAI_REPO:-zomop/Zomai}"
BRANCH="${ZOMAI_BRANCH:-auto-pr-integration}"
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
TMP="$(mktemp -d "${TMPDIR:-/tmp}/zomai-deploy.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

command -v gh >/dev/null 2>&1 || { echo "ERROR: gh belum terinstall" >&2; exit 2; }
command -v git >/dev/null 2>&1 || { echo "ERROR: git belum terinstall" >&2; exit 2; }

echo "→ Clone $ZOMAI_REPO"
git clone --quiet "https://github.com/$ZOMAI_REPO.git" "$TMP/zomai"
cd "$TMP/zomai"
git checkout -q -b "$BRANCH"

echo "→ Salin file integrasi"
mkdir -p api src/utils src/events
cp "$SCRIPT_DIR/api/auto-pr-status.js" api/auto-pr-status.js
cp "$SCRIPT_DIR/src/utils/auto-pr-staff-log.js" src/utils/auto-pr-staff-log.js
cp "$SCRIPT_DIR/src/events/auto-pr-ready.js" src/events/auto-pr-ready.js

for f in api/auto-pr-status.js src/utils/auto-pr-staff-log.js src/events/auto-pr-ready.js; do
  node --check "$f"
done

# .vercelignore Zomai mengecualikan src/ → api/auto-pr-status.js nggak bisa
# require('../src/utils/auto-pr-staff-log') (HTTP 500 FUNCTION_INVOCATION_FAILED).
# Buka pengecualian khusus buat 1 file itu (idempoten).
if [ -f .vercelignore ] && ! grep -q 'auto-pr-staff-log.js' .vercelignore; then
  python3 - <<'PYEOF'
import io
p = '.vercelignore'
lines = io.open(p, encoding='utf-8').read().splitlines()
out = []
for ln in lines:
    if ln.strip() == 'src/':
        out += ['src/*', '!src/utils', 'src/utils/*', '!src/utils/auto-pr-staff-log.js']
    else:
        out.append(ln)
io.open(p, 'w', encoding='utf-8').write('\n'.join(out) + '\n')
PYEOF
  echo "  ✓ .vercelignore: src/utils/auto-pr-staff-log.js dikecualikan dari ignore"
fi

git add .vercelignore api/auto-pr-status.js src/utils/auto-pr-staff-log.js src/events/auto-pr-ready.js
git -c user.name="zomop" -c user.email="zomop@users.noreply.github.com" \
  commit -q -m "feat(auto-pr): staff log 1 pesan via endpoint status (dari zomop/as)"

echo "→ Push branch $BRANCH"
git push -q origin "$BRANCH"

echo "→ Buat PR"
PR_URL="$(gh pr create --repo "$ZOMAI_REPO" --base main --head "$BRANCH" \
  --title "Auto-PR: staff log 1 pesan (status dari zomop/as)" \
  --body "## Apa ini

Sisi **bot** dari integrasi auto-PR. Loop-nya sendiri jalan di GitHub Actions repo \`zomop/as\` (tiap 30 menit) — bot ini hanya menerima laporan progress dan menampilkannya sebagai **SATU pesan** di staff log yang selalu di-edit.

## Yang ditambahkan

- \`api/auto-pr-status.js\` — endpoint Vercel: verifikasi \`x-zomai-key\`, lalu edit pesan staff log.
- \`src/utils/auto-pr-staff-log.js\` — cari channel + upsert 1 pesan (REST murni, tanpa discord.js) + embed + video player YouTube.
- \`src/events/auto-pr-ready.js\` — saat \`ClientReady\`, kirim status \"bot online\" (aktif hanya kalau \`AUTO_PR_ENABLED=true\`).

## Environment variable baru

\`\`\`
AUTO_PR_STATUS_KEY=<acak, sama dengan di workflow zomop/as>
AUTO_PR_ENABLED=true          # opsional: kirim status saat bot online
STAFF_LOG_CHANNEL_ID=1576119707575259216   # opsional kalau nama channel bukan staff-log
\`\`\`

## Catatan

- Loop PR **tidak** di repo ini (token Actions repo ini tidak bisa menulis ke \`zomop/as\`).
- Video: https://youtu.be/2yJgwwDcgV8?feature=shared — URL ditaruh di \`content\` pesan supaya Discord menampilkan player.
- \`node --check\` sudah dijalankan untuk ketiga file.")"

echo
echo "✅ PR dibuat: $PR_URL"
echo
echo "Env yang perlu ada di Vercel (sudah diisi saat setup):"
echo "  AUTO_PR_STATUS_KEY   (wajib — sama dengan workflow zomop/as)"
echo "  AUTO_PR_ENABLED=true (opsional, buat status saat bot online)"
echo
echo "Kalau mau langsung merge: MERGE=1 ./deploy-to-zomai.sh"

if [ "${MERGE:-0}" = 1 ]; then
  echo "→ Merge PR"
  gh pr merge "$PR_URL" --repo "$ZOMAI_REPO" --merge --delete-branch
fi
