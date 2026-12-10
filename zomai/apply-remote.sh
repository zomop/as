#!/usr/bin/env bash
# apply-remote.sh — pasang integrasi auto-PR ke repo bot zomop/Zomai
# TANPA perlu clone zomop/as (file-nya diambil lewat GitHub API).
#
# Buat apa ini?
#   File sumber integrasi ada di repo PRIVATE zomop/as (folder zomai/).
#   Kalau kamu buka sesi Agent di repo Zomai — atau kerja dari komputer yang
#   cuma punya akses baca ke zomop/as — script ini:
#     1. ambil 3 file dari zomop/as lewat GitHub API
#     2. clone zomop/Zomai
#     3. taruh file di api/, src/utils/, src/events/  (dicek sha256 + node --check)
#     4. commit, push branch auto-pr-integration, buka PR
#     5. MERGE=1 (default) → langsung merge → Vercel otomatis deploy
#
# Pakai:
#   bash apply-remote.sh                 # buka PR + merge
#   MERGE=0 bash apply-remote.sh         # buka PR saja
#   SRC_REF=main ZOMAI_REPO=zomop/Zomai bash apply-remote.sh
#
# Setelah merge, endpoint baru:
#   https://zomai-bot-andre-dev4.vercel.app/api/auto-pr-status
# Loop di zomop/as sudah otomatis pakai endpoint itu (workflow jalan tiap 30 menit).

set -euo pipefail

SRC="${SRC_REPO:-zomop/as}"
REF="${SRC_REF:-main}"
REPO="${ZOMAI_REPO:-zomop/Zomai}"
BRANCH="${ZOMAI_BRANCH:-auto-pr-integration}"
TMP="$(mktemp -d "${TMPDIR:-/tmp}/zomai-apply.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

command -v git  >/dev/null 2>&1 || { echo "ERROR: butuh git" >&2; exit 2; }
command -v gh   >/dev/null 2>&1 || { echo "ERROR: butuh gh (gh auth login)" >&2; exit 2; }
command -v node >/dev/null 2>&1 || { echo "ERROR: butuh node (buat node --check)" >&2; exit 2; }

# sha256 file sumber — kalau versi di zomop/as berubah, hash ini harus ikut
# diganti (jaga-jaga jangan sampai memasang file yang salah/corrupt).
declare -A SHA=(
  [auto-pr-status.js]=c0aaf20d6943c1168baaedd97733930c1f66509b99d568365795544f91855d71
  [auto-pr-staff-log.js]=5bbc86f55fdc7facf903a659f1731278bc9ba4baa5a68ad612dd2c8063a72d52
  [auto-pr-ready.js]=46c1375568243186794e99bf6a7276fa579d20baa41a4a9965ea1c1992901fda
)

echo "→ Ambil 3 file dari $SRC@$REF"
mkdir -p "$TMP/files"
ambil() {
  gh api "repos/${SRC}/contents/${1}?ref=${REF}" --jq '.content' | base64 -d > "$TMP/files/$2"
}
ambil zomai/api/auto-pr-status.js      auto-pr-status.js
ambil zomai/src/utils/auto-pr-staff-log.js auto-pr-staff-log.js
ambil zomai/src/events/auto-pr-ready.js     auto-pr-ready.js

for f in auto-pr-status.js auto-pr-staff-log.js auto-pr-ready.js; do
  got="$(sha256sum "$TMP/files/$f" | cut -d' ' -f1)"
  if [ "$got" != "${SHA[$f]}" ]; then
    echo "ERROR: $f tidak cocok (sha256 $got) — versi di $SRC mungkin sudah berubah." >&2
    exit 3
  fi
done
echo "  ✓ 3 file cocok (sha256)"

echo "→ Clone $REPO"
git clone --quiet "https://github.com/$REPO.git" "$TMP/zomai"
cd "$TMP/zomai"
git checkout -q -b "$BRANCH"

echo "→ Taruh file"
mkdir -p api src/utils src/events
cp "$TMP/files/auto-pr-status.js" api/auto-pr-status.js
cp "$TMP/files/auto-pr-staff-log.js" src/utils/auto-pr-staff-log.js
cp "$TMP/files/auto-pr-ready.js" src/events/auto-pr-ready.js

for f in api/auto-pr-status.js src/utils/auto-pr-staff-log.js src/events/auto-pr-ready.js; do
  node --check "$f"
done

# .vercelignore Zomai mengecualikan src/ → modul yang di-require api/auto-pr-status.js
# ikut hilang dari deployment (HTTP 500 FUNCTION_INVOCATION_FAILED). Buka pengecualian.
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
  echo "  ✓ .vercelignore: pengecualian untuk src/utils/auto-pr-staff-log.js"
fi

git add .vercelignore api/auto-pr-status.js src/utils/auto-pr-staff-log.js src/events/auto-pr-ready.js
git -c user.name="zomop" -c user.email="zomop@users.noreply.github.com" \
  commit -q -m "feat(auto-pr): staff log 1 pesan via endpoint status (dari zomop/as)"

echo "→ Push branch $BRANCH"
git push -q origin "$BRANCH"

echo "→ Buka PR"
PR_URL="$(gh pr create --repo "$REPO" --base main --head "$BRANCH" \
  --title "Auto-PR: staff log 1 pesan (status dari zomop/as)" \
  --body "## Apa ini

Sisi **bot** dari integrasi auto-PR. Loop-nya jalan di GitHub Actions repo \`zomop/as\` (tiap 30 menit) — bot ini menerima laporan progress dan menampilkannya sebagai **SATU pesan** di staff log yang selalu di-edit.

## Yang ditambahkan

- \`api/auto-pr-status.js\` — endpoint Vercel: verifikasi \`x-zomai-key\`, lalu edit pesan staff log.
- \`src/utils/auto-pr-staff-log.js\` — cari channel + upsert 1 pesan (REST murni) + embed + video player YouTube.
- \`src/events/auto-pr-ready.js\` — saat \`ClientReady\`, kirim status \"bot online\" (aktif kalau \`AUTO_PR_ENABLED=true\`).

## Env yang perlu ada di Vercel

\`\`\`
AUTO_PR_STATUS_KEY   # sudah diset saat setup (sama dengan workflow zomop/as)
STAFF_LOG_CHANNEL_ID=1576119707575259216
\`\`\`

## Catatan

- Loop PR **tidak** di repo ini: token Actions repo ini tidak bisa menulis ke \`zomop/as\`.
- Video: https://youtu.be/2yJgwwDcgV8?feature=shared — URL di \`content\` pesan → player native Discord.")"

echo
echo "✅ PR: $PR_URL"

if [ "${MERGE:-1}" = 1 ]; then
  echo "→ Merge PR"
  gh pr merge "$PR_URL" --repo "$REPO" --merge --delete-branch
  echo "✅ Merged. Vercel otomatis deploy produksi (project zomai-bot, branch main)."
else
  echo "PR dibiarkan terbuka (MERGE=0)."
fi

echo
echo "Cek deployment: https://vercel.com/andre-dev4/zomai-bot/deployments"
echo "Endpoint:       https://zomai-bot-andre-dev4.vercel.app/api/auto-pr-status"
