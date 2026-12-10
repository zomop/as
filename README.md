# ⚡ Auto PR Toolkit

Kumpulan script untuk **membuat Pull Request otomatis, merge, lalu mengulang** — bisa untuk repo pribadi, bot Discord yang jalan 24/7, atau Termux di HP.

Semua script bekerja dengan **GitHub REST API** langsung. Versi ringan tidak butuh `git`, `gh`, atau `jq`.

---

## 📁 Isi repo

| File | Untuk apa | Butuh |
|---|---|---|
| [`auto-pr-lite.sh`](auto-pr-lite.sh) | PR otomatis super ringan untuk **Termux/Android** | `bash`, `curl` |
| [`auto-pr.js`](auto-pr.js) | Mesin PR otomatis (dipakai `auto-pr-runner.js`) | Node.js 18+ |
| [`auto-pr-runner.js`](auto-pr-runner.js) | Jalankan mesin di atas sekali + lapor progress ke bot Zomai | Node.js 18+ |
| [`.github/workflows/auto-pr.yml`](.github/workflows/auto-pr.yml) | **Loop 24/7 nonstop** (shift 5j45m + self-dispatch) | GitHub Actions |
| [`.github/workflows/auto-pr-watchdog.yml`](.github/workflows/auto-pr-watchdog.yml) | Nyalakan lagi loop kalau mati (cek tiap 15 menit) | GitHub Actions |
| [`auto-pr.sh`](auto-pr.sh) | Versi lama berbasis `git` + `gh` | `git`, `gh` |
| [`merge-all-prs.go`](merge-all-prs.go) | Merge semua PR terbuka di semua repo milikmu | Go, `gh` |
| [`ecosystem.config.js`](ecosystem.config.js) | Contoh config **PM2** untuk bot + auto-PR | Node.js, PM2 |
| [`zomai/`](zomai/) | Paket integrasi ke bot **zomop/Zomai**: endpoint status + staff log 1 pesan + script deploy | Node.js 18+ |

---

## 🔁 Cara kerja

Satu iterasi = satu PR:

1. Ambil SHA `main` terbaru (atau pakai cache dari merge sebelumnya).
2. Buat branch baru `auto/pr-N-<timestamp>`.
3. Ambil isi file lama (default `AUTO_PR_LOG.md`), tambahkan satu baris.
4. Commit file ke branch.
5. Buat PR.
6. Merge PR.
7. Hapus branch (background).
8. Ulangi.

Kalau merge gagal karena `main` berubah atau branch kedaluwarsa, script otomatis:

- ambil `main` terbaru,
- pindahkan branch ke `main` terbaru (`PATCH git/refs`, PR tetap terbuka),
- tulis ulang file di atasnya,
- merge ulang (maksimal 3x percobaan).

---

## 📱 Install di Termux (paling ringan)

```bash
pkg install curl -y

# token: cara paling ringan
export GH_TOKEN=ghp_xxx

# atau login via gh
# pkg install gh -y && gh auth login

curl -L -o apr.sh https://raw.githubusercontent.com/zomop/as/main/auto-pr-lite.sh
chmod +x apr.sh

REPO=zomop/as ./apr.sh          # loop tanpa batas, Ctrl+C untuk berhenti
```

Opsi:

```bash
COUNT=10 REPO=zomop/as ./apr.sh          # hanya 10 PR lalu berhenti
DRY_RUN=1 REPO=zomop/as ./apr.sh         # simulasi, tidak bikin PR
FILE=LOG.md REPO=zomop/as ./apr.sh       # ganti file target
RATE_PERCENT=50 REPO=zomop/as ./apr.sh   # pakai maksimal 50% kuota GitHub
MAX_PR_PER_HOUR=30 REPO=zomop/as ./apr.sh
DEBUG=1 REPO=zomop/as ./apr.sh           # lihat request API
```

UI-nya ada gradient, spinner animasi, progress bar, statistik live, dan info kuota GitHub.

---

## 🤖 Terhubung ke Discord bot `zomop/Zomai` (jalan otomatis)

Bot Zomai adalah **Vercel serverless** (slash command via `/api/interactions`), jadi
tidak ada proses 24/7 untuk naruh loop. Karena itu loop-nya jalan di **GitHub Actions
repo ini** dan melapor ke bot lewat HTTPS:

```
GitHub Actions (24/7, shift 5j45m)      bot Zomai (Vercel)
auto-pr.yml  → auto-pr-runner.js  ───▶  /api/auto-pr-status
                 └─ auto-pr.js              └─ EDIT 1 pesan #staff-log
                    (PR + merge di zomop/as)     + video player YouTube
```

Semua sudah terpasang dan jalan sendiri — tidak ada yang perlu dijalankan manual.
Kalau mau menjalankan sekarang juga: **Actions → "Auto PR — Zomai" → Run workflow**.

Yang dikerjakan oleh workflow itu (`.github/workflows/auto-pr.yml`):

1. `node auto-pr-runner.js` — jalankan `auto-pr.js` **nonstop** (`AUTO_PR_COUNT=0`).
2. Tiap iterasi: buat PR baru di repo ini, lalu langsung merge, lalu hapus branch-nya.
3. Setiap progress di-POST ke `https://zomai-bot-andre-dev4.vercel.app/api/auto-pr-status`
   → bot meng-edit **satu** pesan di `#staff-log` (`1576119707575259216`).

Biar beneran 24/7, job-nya jalan maksimal **5 jam 45 menit** (batas GitHub Actions),
lalu di akhir job dia **men-trigger dirinya sendiri** — run baru langsung antre dan
nyambung begitu job lama selesai. `auto-pr-watchdog.yml` ngecek tiap 15 menit:
kalau chain-nya putus, dia nyalakan lagi. Jadi nggak ada jeda lebih dari ±15 menit.

Sisi bot-nya dipasang lewat satu script (sudah dijalankan, tinggal ulangi kalau ada perubahan):

```bash
MERGE=1 ./zomai/deploy-to-zomai.sh
```

Script itu menyalin `api/auto-pr-status.js`, `src/utils/auto-pr-staff-log.js`, dan
`src/events/auto-pr-ready.js` ke repo `zomop/Zomai`, lalu buka PR (dan merge kalau
`MERGE=1`). Vercel otomatis deploy setelah merge.

**PR dibuat di `zomop/as`, bukan di repo bot.** Bot hanya menerima laporan progress.

Panduan lengkap (env var, webhook, troubleshooting): [`zomai/README.md`](zomai/README.md).

### 📨 Staff log: 1 pesan yang selalu di-edit

Bot mengirim **1 pesan** di `#staff-log`, lalu **meng-edit** pesan itu di setiap
progress — bukan spam pesan baru. Isinya: repo, PR terakhir (bisa diklik), merged,
gagal, kuota GitHub, durasi run, interval, tombol ▶️ Video / 📦 Repo / 🔀 PR, dan
**video player YouTube** (`https://youtu.be/2yJgwwDcgV8?feature=shared`) karena
URL-nya ditaruh di `content` pesan.

Pesan dikenali dari judul embed `⚙️ Auto PR — Staff Log`, jadi walaupun bot restart,
pesannya tetap satu. Permission bot: **SendMessages** + **ReadMessageHistory**.

### 🔑 Kredensial: pakai akun mana?

Tidak ada akun baru yang perlu dibuat:

| Token | Untuk | Keterangan |
|---|---|---|
| `DISCORD_TOKEN` | Login bot Discord | Sudah ada di Vercel |
| `AUTO_PR_STATUS_KEY` | Autentikasi laporan `as` → bot | Acak, sama di workflow & Vercel |
| `AUTO_PR_GH_TOKEN` | Bikin + merge PR di `zomop/as` | **PAT milik lo**, disimpan sebagai Actions secret |

#### Mau PR-nya atas nama lo (bukan `github-actions[bot]`)

Cara pasangnya **cuma sekali**, nggak perlu ubah kode:

1. Bikin token di GitHub: **Settings → Developer settings → Personal access tokens →
   Tokens (classic) → Generate new token (classic)**.
   Centang scope **`repo`** (full control repository). Fine-grained juga bisa:
   `Contents: Read & write` + `Pull requests: Read & write` untuk `zomop/as`.
2. Buka repo **`zomop/as` → Settings → Secrets and variables → Actions →
   New repository secret**.
   - Name: `AUTO_PR_GH_TOKEN`
   - Secret: `ghp_...` tadi → **Add secret**.
   > ⚠️ Token **jangan** ditempel di chat, di file repo, atau di `.env`.
   > Cuma boleh hidup di tempat itu (Actions secret) — GitHub yang menyimpannya terenkripsi.
3. (Opsional) Masih di halaman yang sama, tab **Variables** (bukan Secrets), tambah:
   - `AUTO_PR_AUTHOR_NAME` → nama yang mau tampil di commit (mis. `zomop`)
   - `AUTO_PR_AUTHOR_EMAIL` → **email yang terverifikasi** di akun GitHub
     (Settings → Emails). Kalau salah, commit tetap jalan tapi avatarnya nggak nyambung ke profil.
4. Selesai. Workflow otomatis pakai token itu — kalau `AUTO_PR_GH_TOKEN` kosong,
   dia balik ke token bawaan (`github-actions[bot]`), jadi loop nggak pernah mati.

Setelah secret terisi, PR & commit baru bakal tercatat atas nama lo.
Run yang lagi jalan masih pakai token lama — cancel & dispatch ulang
(atau tunggu shift berikutnya, maks 5j45m) biar langsung kepakai.

### Alternatif: jalankan sebagai proses terpisah (PM2)

Kalau bot dijalankan di VPS dengan PM2:

```bash
pm2 start ecosystem.config.js
pm2 logs auto-pr
pm2 stop auto-pr
```

Contoh `ecosystem.config.js` sudah tersedia di repo ini.

### Alternatif: systemd (VPS)

```ini
# /etc/systemd/system/auto-pr.service
[Unit]
Description=Auto PR 24/7
After=network-online.target

[Service]
Type=simple
WorkingDirectory=/opt/bot
Environment=REPO=zomop/as
Environment=GH_TOKEN=ghp_xxx
Environment=RATE_PERCENT=50
Environment=MAX_PR_PER_HOUR=30
ExecStart=/usr/bin/bash /opt/bot/auto-pr-lite.sh
Restart=always
RestartSec=10

[Install]
WantedBy=multi-user.target
```

```bash
sudo systemctl daemon-reload
sudo systemctl enable --now auto-pr
```

---

## 🛡️ Rate limit & "persen" (biar tidak kena limit/block)

GitHub membatasi request API per jam:

- **5.000 request/jam** untuk token PAT biasa.
- Bisa lebih tinggi untuk GitHub App (contoh di tes: 12.500).
- Ada juga **secondary rate limit**: terlalu banyak request bersamaan/terlalu cepat → 403/429.

Script ini punya 3 lapis pengaman:

### 1. `RATE_PERCENT` (default 50)

Artinya: **script hanya boleh memakai maksimal 50% dari kuota per jam**.

Rumusnya:

```
batas pakai = limit × RATE_PERCENT / 100
berhenti kalau (limit - remaining) >= batas pakai
```

Contoh dengan limit 5.000:

| `RATE_PERCENT` | Berhenti saat terpakai | Sisa untuk bot lain |
|---|---|---|
| 90 | 4.500 | 500 |
| 50 | 2.500 | 2.500 |
| 10 | 500 | 4.500 |

Kalau sudah menyentuh batas, script **tidur sampai kuota reset** (`x-ratelimit-reset`), lalu lanjut.

### 2. `MAX_PR_PER_HOUR` (default 30)

Batas jumlah PR per jam, terlepas dari kuota API.

- `30` → maksimal 30 PR/jam (±1 PR tiap 2 menit).
- `0` → tanpa batas (risiko lebih tinggi kena flag spam).

### 3. `MIN_GAP_MS` (default 200 ms)

Jeda minimal antar request, supaya tidak dianggap flood.

### 4. 403/429 otomatis

Script membaca header `Retry-After` / `x-ratelimit-reset`, lalu tidur dan retry (maksimal 3x).

> ⚠️ **Penting:** throttle mengurangi risiko, tapi **tidak menjamin** bebas block. Membuat PR tanpa henti bisa dianggap spam oleh GitHub. Pakai repo khusus, akun bot, dan jaga `MAX_PR_PER_HOUR` rendah.

---

## ⚙️ Semua opsi

### `auto-pr-lite.sh` (Termux)

| Variabel | Default | Keterangan |
|---|---|---|
| `REPO` | (deteksi dari git) | `owner/repo` |
| `FILE` | `AUTO_PR_LOG.md` | File yang diubah |
| `BASE_BRANCH` | `main` | Branch target |
| `COUNT` | `0` | Jumlah PR (0 = tanpa batas) |
| `DRY_RUN` | `0` | `1` = simulasi |
| `SLEEP` | `0.3` | Jeda antar PR (detik) |
| `RATE_PERCENT` | `50` | Maksimal % kuota GitHub |
| `MAX_PR_PER_HOUR` | `30` | Batas PR/jam (0 = tanpa batas) |
| `MIN_GAP_MS` | `200` | Jeda minimal antar request (ms) |
| `DEBUG` | `0` | `1` = tampilkan request API |

### `auto-pr.js` (Discord bot / Node.js)

| Variabel | Default | Keterangan |
|---|---|---|
| `AUTO_PR_ENABLED` | `false` | Harus `true` supaya jalan saat di-require |
| `GH_TOKEN` / `GITHUB_TOKEN` | — | Token GitHub |
| `AUTO_PR_REPO` | `zomop/as` | Repo target |
| `AUTO_PR_FILE` | `AUTO_PR_LOG.md` | File yang diubah |
| `AUTO_PR_BASE` | `main` | Branch target |
| `AUTO_PR_RATE_PERCENT` | `50` | Maksimal % kuota |
| `AUTO_PR_MAX_PER_HOUR` | `30` | Batas PR/jam (0 = tanpa batas) |
| `AUTO_PR_MIN_GAP_MS` | `1000` | Jeda minimal antar request |
| `AUTO_PR_COUNT` | `0` | Jumlah PR (0 = tanpa batas) |
| `AUTO_PR_DRY_RUN` | `false` | `true` = simulasi |
| `AUTO_PR_MERGE_METHOD` | `merge` | `merge` / `squash` / `rebase` |

---

## 🚨 Peringatan & etika

- **Jangan commit token** ke repo. Pakai environment variable (Railway/Render/Termux).
- Pakai **fine-grained PAT** dengan permission minimum: `Contents: Read & write`, `Pull requests: Read & write` untuk repo target saja.
- **Pakai repo khusus** untuk latihan/volume tinggi, jangan repo utama.
- **Pakai akun bot** kalau mau jalan 24/7 dengan volume besar.
- Membuat PR otomatis dalam jumlah besar bisa melanggar [GitHub Terms of Service](https://docs.github.com/en/site-policy/github-terms/github-terms-of-service) dan berisiko akun di-suspend. Gunakan dengan bijak.
- Script ini **tidak** untuk memanipulasi contribution graph atau metrik GitHub.

---

## 🔧 Troubleshooting

| Gejala | Penyebab | Solusi |
|---|---|---|
| `401 Unauthorized` | token salah/kedaluwarsa | Buat token baru, cek `GH_TOKEN` |
| `403 Forbidden` | rate limit atau token tidak punya akses | Tunggu reset, cek permission token |
| `404 Not Found` | repo salah atau token tidak punya akses | Cek `REPO`, cek scope token |
| `409` / `422` saat commit | cache blob kedaluwarsa | Script otomatis ambil ulang dan retry |
| `fetch failed` (Node) | Node < 18, TLS/proxy khusus | Upgrade Node; di sandbox tertentu set `NODE_EXTRA_CA_CERTS` |
| Branch `auto/pr-*` masih ada | penghapusan di background | Normal; bisa dihapus manual |
| Dua instance jalan | bot restart spawn lagi | Lock otomatis mencegah instance kedua |

---

## ❓ FAQ

**Bisa jalan di Termux?**
Bisa — pakai `auto-pr-lite.sh`. Ringan, tidak clone repo.

**Bisa jalan di Discord bot?**
Bisa — pakai `auto-pr.js`, tanpa `bash`/`curl`. Tinggal `require()` dan set env.

**Aman dari block GitHub?**
Throttle (`RATE_PERCENT`, `MAX_PR_PER_HOUR`, `MIN_GAP_MS`, retry 403/429) mengurangi risiko, tapi tidak ada jaminan. Volume besar tetap berisiko dianggap spam.

**Kenapa nomor `Update #N` bisa melompat?**
Nomor dihitung dari jumlah baris `- Update #` di file, jadi kalau file diubah manual nomornya ikut menyesuaikan.

**Bagaimana cara berhenti?**
- Termux: `Ctrl+C`
- PM2: `pm2 stop auto-pr`
- Discord bot: set `AUTO_PR_ENABLED=false` lalu restart bot

**Apakah bisa dipakai untuk repo lain?**
Bisa. Salin `auto-pr.js` atau `auto-pr-lite.sh` ke repo mana saja, lalu set `AUTO_PR_REPO` / `REPO`.

---

## 🧭 Ringkasan cepat

```bash
# Termux
export GH_TOKEN=ghp_xxx
REPO=zomop/as ./auto-pr-lite.sh

# Discord bot (Node.js)
#   1) salin auto-pr.js ke src/utils/
#   2) require('./utils/auto-pr').startAutoPr()
#   3) set AUTO_PR_ENABLED=true + GH_TOKEN + AUTO_PR_REPO
```

Selamat mencoba 🚀
