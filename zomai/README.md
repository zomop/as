# 🤖 Integrasi Auto-PR: `zomop/as` ⇄ bot Zomai

Dua repo ini sekarang saling terhubung **tanpa perlu dijalanin manual**:

```
┌─────────────────────────────── zomop/as (private) ───────────────────────────────┐
│  .github/workflows/auto-pr.yml   ← jalan NONSTOP 24/7 (shift 5j45m)             │
│    └─ auto-pr-runner.js                                                       │
│         └─ auto-pr.js        → bikin PR + merge di zomop/as                    │
└───────────────────────────────────┬────────────────────────────────────────────┘
                                    │ POST /api/auto-pr-status
                                    │ (header x-zomai-key, tiap progress)
                                    ▼
┌────────────────────────── zomop/Zomai (bot, Vercel serverless) ─────────────────┐
│  api/auto-pr-status.js  → terima status, cari 1 pesan staff log, EDIT pesan itu │
│  src/utils/auto-pr-staff-log.js → render embed + video player YouTube           │
│  src/events/auto-pr-ready.js → pas bot online, tampilkan pesan pertama          │
└──────────────────────────────────────────────────────────────────────────────────┘
                                    │
                                    ▼
                   #staff-log (1576119707575259216) — 1 pesan, selalu di-update
                   ▶ video YouTube: https://youtu.be/2yJgwwDcgV8?feature=shared
```

**Kenapa loop-nya di Actions `zomop/as`, bukan di dalam bot?**

Bot Zomai jalan sebagai **Vercel serverless** (`/api/interactions`) — tidak ada
proses yang nyala terus, jadi nggak mungkin naruh loop 24/7 di situ. Bot juga
jalan di GitHub Actions (workflow `bot-online.yml`), tapi token bawaan Actions di
repo bot **hanya bisa menulis ke repo bot sendiri**, sedangkan `zomop/as` itu
repo private terpisah. Workflow di `zomop/as` pakai token bawaan yang otomatis
punya akses tulis ke repo itu → jalan tanpa perlu menyimpan token siapa pun.

## 📁 File di paket ini

| File | Dipasang di | Fungsi |
| --- | --- | --- |
| `src/utils/auto-pr-staff-log.js` | `zomop/Zomai` | Cari channel + **edit 1 pesan** staff log (REST murni, tanpa `discord.js`) |
| `api/auto-pr-status.js` | `zomop/Zomai` | Endpoint Vercel: terima progress dari Actions, langsung edit pesan |
| `src/events/auto-pr-ready.js` | `zomop/Zomai` | Saat `ClientReady`, kirim status "bot online" supaya pesan sudah ada |
| `deploy-to-zomai.sh` | lokal | Salin 3 file di atas ke repo bot, buka PR, (opsional) merge |
| `apply-remote.sh` | lokal / sesi lain | Sama, tapi file-nya diambil lewat GitHub API (tanpa clone `zomop/as`) |
| `../auto-pr-runner.js` | `zomop/as` | Jalankan `auto-pr.js` sekali + lapor tiap progress ke bot |
| `../.github/workflows/auto-pr.yml` | `zomop/as` | Loop 24/7: shift 5j45m + self-dispatch + tombol **Run workflow** |
| `../.github/workflows/auto-pr-watchdog.yml` | `zomop/as` | Nyalakan lagi loop kalau mati (tiap 15 menit) |

## 🚀 Deploy ke Zomai

```bash
MERGE=1 ./zomai/deploy-to-zomai.sh
```

Yang dilakukan script itu:

1. clone `zomop/Zomai`
2. salin 3 file ke `src/utils/`, `src/events/`, `api/`
3. commit ke branch `auto-pr-integration`, push, buka PR
4. `MERGE=1` → langsung merge ke `main`

Setelah merge, Vercel otomatis deploy produksi (project `zomai-bot`,
branch `main`). Endpoint baru: `https://zomai-bot-andre-dev4.vercel.app/api/auto-pr-status`.

### Kalau sesi kamu tidak punya akses tulis ke `zomop/Zomai`

`apply-remote.sh` ambil ketiga file itu lewat **GitHub API** dari `zomop/as`,
jadi tidak perlu clone repo `as` dulu:

```bash
bash apply-remote.sh          # buka PR + merge
MERGE=0 bash apply-remote.sh  # buka PR saja
```

Cocok dipakai dari sesi Agent yang dibuka di repo `zomop/Zomai`, atau dari
komputer yang cuma punya akses baca ke `zomop/as`.

### Wajib: `.vercelignore` repo Zomai

`.vercelignore` Zomai aslinya mengecualikan `src/`, padahal
`api/auto-pr-status.js` meng-`require` modul dari `src/utils/`. Akibatnya
function-nya **HTTP 500 `FUNCTION_INVOCATION_FAILED`** dan pesan staff log
nggak pernah muncul. Pastikan isinya:

```
src/*
!src/utils
src/utils/*
!src/utils/auto-pr-staff-log.js
data/
Dockerfile
railway.toml
render.yaml
.env
```

`deploy-to-zomai.sh` dan `apply-remote.sh` sudah menambal ini otomatis
(idempoten), jadi cukup jalankan salah satunya lagi kalau lama-lama berubah.

### Izin yang wajib dibuka sekali (repo `zomop/as`)

**`zomop/as` → Settings → Actions → General → Workflow permissions** →
centang **"Allow GitHub Actions to create and approve pull requests"** → Save.

Tanpa itu loop-nya masih bisa bikin branch, tapi ditolak saat bikin PR:
`GitHub Actions is not permitted to create or approve pull requests`.
Setelah dicentang, run berikutnya otomatis jalan normal (tidak perlu ubah kode).

Lalu isi **satu** env var di Vercel (sudah diisi saat setup):

| Env | Nilai | Untuk |
| --- | --- | --- |
| `AUTO_PR_STATUS_KEY` | kunci acak yang sama dengan di workflow `as` | memastikan hanya workflow `as` yang bisa mengedit pesan |
| `AUTO_PR_ENABLED` | `true` | menyalakan `auto-pr-ready.js` saat bot online |
| `STAFF_LOG_CHANNEL_ID` | `1576119707575259216` | kalau nama channel bukan `staff-log` |
| `AUTO_PR_YOUTUBE_URL` | opsional | ganti video bawaan |

## ⚙️ Environment variable

### Di bot (`zomop/Zomai` → Vercel → Settings → Environment Variables)

| Variabel | Wajib | Default | Keterangan |
| --- | --- | --- | --- |
| `DISCORD_TOKEN` | ✅ | — | sudah ada dari deploy bot |
| `AUTO_PR_STATUS_KEY` | ✅ | — | harus sama dengan `AUTO_PR_STATUS_KEY` di workflow `as` |
| `AUTO_PR_ENABLED` | ⬜ | `false` | `true` = kirim status "bot online" ke staff log |
| `STAFF_LOG_CHANNEL_ID` | ⬜ | cari nama `staff-log` | `1576119707575259216` |
| `AUTO_PR_YOUTUBE_URL` | ⬜ | `https://youtu.be/2yJgwwDcgV8?feature=shared` | video di pesan |

### Di `zomop/as` (sudah tertulis di `.github/workflows/auto-pr.yml`)

| Variabel | Nilai sekarang | Keterangan |
| --- | --- | --- |
| `AUTO_PR_COUNT` | `0` | `0` = tanpa batas (loop nonstop sampai shift habis) |
| `AUTO_PR_RATE_PERCENT` | `50` | pakai maksimal 50% kuota GitHub API |
| `AUTO_PR_MAX_PER_HOUR` | `30` | rem tambahan kalau workflow dijalankan manual berkali-kali |
| `AUTO_PR_STATUS_URL` | `…/api/auto-pr-status?channel=1576119707575259216` | tujuan laporan |
| `AUTO_PR_STATUS_KEY` | kunci yang sama dengan Vercel | jangan diedit sebagian |

Loop-nya jalan **nonstop**: job shift 5 jam 45 menit, lalu self-dispatch nyambung
ke run berikutnya. Cron `0 */6 * * *` di workflow itu cuma pengaman kalau
chain-nya putus; `auto-pr-watchdog.yml` ngecek tiap 15 menit buat nyalain lagi.

## 📨 Staff log: 1 pesan yang selalu di-edit

- Pesan **dikirim satu kali**, lalu selalu **di-edit** di setiap progress
  (mulai → PR dibuat → merged → kuota → selesai). Tidak ada spam pesan baru.
- Isi embed: repo, PR terakhir (link), merged, gagal, kuota GitHub, durasi run,
  interval, dan tombol **▶️ Video / 📦 Repo / 🔀 PR**.
- `content` pesan berisi URL YouTube → Discord menampilkan **video player**
  langsung di dalam chat, bisa diputar tanpa buka browser.
- Pesan dikenali dari judul embed `⚙️ Auto PR — Staff Log`, jadi walau bot
  restart (Actions 5h45m) pesannya tetap satu.
- Permission bot di channel itu: **SendMessages** + **ReadMessageHistory**.

### Kenapa videonya link, bukan file mp4 di repo?

Discord tidak bisa memutar file mp4 dari link GitHub mentah, dan batas upload
bot cuma ±25 MB. Link `youtu.be` justru memberi player native di Discord —
persis yang diminta ("langsung play"). Kalau tetap mau file lokal:

```bash
yt-dlp -f mp4 "https://youtu.be/2yJgwwDcgV8" -o video.mp4   # butuh yt-dlp + ffmpeg
```

## 🔁 Webhook GitHub → bot (opsional, tidak wajib)

Alur utama di atas **tidak butuh webhook** — status sudah mengalir lewat
`POST /api/auto-pr-status`. Kalau mau notifikasi mentah per event GitHub
(PR opened/closed, push, issue, release, star) ke channel Discord:

- **Payload URL:** `https://zomai-bot-andre-dev4.vercel.app/api/github-webhook?channel=1576119707575259216`
- **Content type:** `application/json`
- **Secret:** sama dengan env `GITHUB_WEBHOOK_SECRET` di Vercel
- **Events:** `Pull requests`, `Pushes`, `Issues`, `Releases`, `Stars`

Caranya: **GitHub → repo `zomop/as` → Settings → Webhooks → Add webhook**.
(Tidak bisa dibuat lewat API dari sini karena butuh izin `admin:repo_hook`.)

## 🔑 Kredensial: pakai akun mana?

Tidak ada akun baru yang perlu dibuat:

- Loop di `zomop/as` memakai **token bawaan GitHub Actions** → PR-nya bertuliskan
  `github-actions[bot]`. Tidak ada token tersimpan di repo.
- Kalau mau PR-nya **atas nama akun sendiri**: buat fine-grained PAT
  (permission `Contents: Read & write` + `Pull requests: Read & write` untuk
  `zomop/as`), simpan sebagai **Actions secret** di `zomop/as`
  (Settings → Secrets and variables → Actions), lalu ganti satu baris di
  workflow: `GH_TOKEN: ${{ secrets.GH_PAT }}`.

## 🧪 Tes

### 1. Endpoint bot (dari laptop/CI)

```bash
curl -X POST "https://zomai-bot-andre-dev4.vercel.app/api/auto-pr-status?channel=1576119707575259216" \
  -H "content-type: application/json" \
  -H "x-zomai-key: <AUTO_PR_STATUS_KEY>" \
  -d '{"status":"🧪 Tes manual","repo":"zomop/as","merged":0,"failed":0,"maxPerHour":30}'
```

Balasan `{"ok":true,"action":"created"}` (pertama) lalu `{"action":"edited"}`.

### 2. Loop tanpa Discord

```bash
GH_TOKEN=… AUTO_PR_COUNT=1 AUTO_PR_DRY_RUN=true node auto-pr-runner.js
```

### 3. Beneran, 1 PR

Jalankan workflow: **Actions → Auto PR — Zomai → Run workflow**, lalu cek
`AUTO_PR_LOG.md` bertambah dan staff log berubah.

## ⚠️ Peringatan

- Membuat PR tanpa henti bisa dianggap spam. `AUTO_PR_MAX_PER_HOUR=30` itu ±720
  PR/hari — kalau mau lebih tenang, turunkan jadi `6`–`12` di workflow (1 baris).
- Workflow pakai `permissions: contents: write, pull-requests: write` — jangan
  ditambah `secrets: write` dsb.
- Kalau `zomop/as` suatu saat dibuat publik: pindahkan `AUTO_PR_STATUS_KEY` ke
  Actions secret dan ganti kuncinya.

## ❓ FAQ

**Kok pesannya nggak muncul?**
Cek log workflow `as` → baris `lapor ke Zomai: HTTP …`. Kalau `401`, kunci di
workflow dan di Vercel beda. Kalau `503`, `AUTO_PR_STATUS_KEY` belum diset di
Vercel. Kalau `502` + pesan Discord, bot belum punya permission di channel itu.

**Kok PR-nya dibuat `github-actions[bot]`?**
Itu token bawaan workflow. Lihat bagian "Kredensial" untuk pakai akun sendiri.

**Bot-nya harus online terus?**
Tidak. Yang mengirim pesan adalah endpoint Vercel (selalu nyala). Bot gateway
di Actions cuma menambahkan pesan "bot online" saat nyala.

**Bisa dipakai buat repo lain?**
Bisa — ganti `AUTO_PR_REPO` dan `AUTO_PR_BASE` di workflow, pastikan repo target
boleh ditulis token workflow itu.
