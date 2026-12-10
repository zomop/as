# 🤖 Integrasi Auto-PR ke bot Zomai

Paket ini bikin **bot Discord Zomai** menjalankan auto-PR 24/7, tapi **PR-nya dibuat di repo `zomop/as`** — bukan di repo bot. Zomai cuma jadi runner + reporter.

```
┌─────────────────┐         ┌──────────────────────┐
│  zomop/Zomai    │  buat PR │  zomop/as            │
│  (Discord bot)  │ ───────▶ │  (repo target)       │
│  jalan 24/7     │          │  PR dibuat & merge   │
└─────────────────┘          └──────────┬───────────┘
        │                                │
        │  edit 1 pesan "staff log"      │ webhook (opsional)
        ▼                                ▼
┌─────────────────┐          ┌──────────────────────┐
│  Discord        │          │  Zomai webhook server│
│  staff-log      │          │  /webhook/github     │
└─────────────────┘          └──────────────────────┘
```

---

## 📁 File di paket ini

| File | Fungsi |
|---|---|
| [`deploy-to-zomai.sh`](deploy-to-zomai.sh) | Deploy sekali jalan: clone Zomai, salin file, buka PR |
| [`src/utils/auto-pr-staff-log.js`](src/utils/auto-pr-staff-log.js) | Kirim **1 pesan** staff log yang di-edit tiap progress |
| [`src/events/auto-pr-ready.js`](src/events/auto-pr-ready.js) | Nyalakan auto-PR setelah bot ready |
| [`../auto-pr.js`](../auto-pr.js) | Runner auto-PR (sumber; disalin ke `src/utils/auto-pr.js` saat deploy) |

> `src/utils/auto-pr.js` di repo ini adalah salinan dari [`../auto-pr.js`](../auto-pr.js) (sumber utama). Script deploy otomatis menyalin versi terbaru.

---

## 🚀 Deploy ke Zomai (sekali jalan)

Butuh `git` + `gh` yang sudah login:

```bash
./deploy-to-zomai.sh
```

Script akan:

1. Clone `zomop/Zomai`.
2. Salin 3 file integrasi.
3. Commit ke branch `auto-pr-integration`.
4. Push + buka PR.

Setelah PR terbuka, isi environment variable di **Railway/Render** (lihat tabel di bawah), lalu merge PR-nya.

Kalau mau langsung merge:

```bash
MERGE=1 ./deploy-to-zomai.sh
```

---

## ⚙️ Environment variable

Isi di Railway/Render (atau `.env` kalau jalan lokal):

| Variabel | Wajib | Default | Keterangan |
|---|---|---|---|
| `AUTO_PR_ENABLED` | ✅ | `false` | Harus `true` supaya auto-PR jalan |
| `GH_TOKEN` | ✅ | — | Token GitHub untuk bikin PR di `zomop/as` |
| `AUTO_PR_REPO` | — | `zomop/as` | Repo tujuan PR. **Jangan diubah ke repo bot** kalau mau PR-nya di `as` |
| `AUTO_PR_RATE_PERCENT` | — | `50` | Maksimal % kuota GitHub per jam |
| `AUTO_PR_MAX_PER_HOUR` | — | `30` | Batas PR per jam (`0` = tanpa batas) |
| `AUTO_PR_FILE` | — | `AUTO_PR_LOG.md` | File yang diubah tiap PR |
| `AUTO_PR_BASE` | — | `main` | Branch target |
| `AUTO_PR_DRY_RUN` | — | `false` | `true` = simulasi, tidak bikin PR |
| `STAFF_LOG_CHANNEL_ID` | — | auto | ID channel staff log. Kalau kosong, cari channel bernama `staff-log` / `stafflog` / `staff_log` / `log-staff` / `staff-logs` |
| `STAFF_LOG_MESSAGE_ID` | — | auto | ID pesan staff log. Kalau kosong, bot kirim 1 pesan baru dan simpan ID-nya di `data/auto-pr-staff-log.json` |
| `AUTO_PR_YOUTUBE_URL` | — | `https://youtu.be/2yJgwwDcgV8?feature=shared` | Link video yang muncul di pesan staff log |
| `AUTO_PR_MIN_GAP_MS` | — | `1000` | Jeda minimal antar request (ms) |
| `AUTO_PR_COUNT` | — | `0` | Jumlah PR (`0` = tanpa batas) |
| `AUTO_PR_MERGE_METHOD` | — | `merge` | `merge` / `squash` / `rebase` |

---

## 📨 Staff log: 1 pesan yang selalu di-edit

Bot **tidak spam pesan baru**. Alurnya:

1. Saat bot ready, cari channel staff log.
2. Kirim **1 pesan** berisi:
   - Link video YouTube (di content, jadi Discord menampilkan **video player**)
   - Embed dengan detail: repo, PR terakhir (bisa diklik), merged, gagal, kuota GitHub, uptime, kecepatan, interval
   - Tombol **▶️ Video** dan **📦 Repo**
3. Setiap progress (mulai, iterasi, PR dibuat, merged, gagal, rate limit, selesai) → pesan **di-edit**, bukan dikirim ulang.
4. Edit dibatasi maksimal 1x per 2,5 detik supaya tidak kena rate limit Discord.

### Channel staff log

Buat channel dengan nama salah satu dari:

```
staff-log
stafflog
staff_log
log-staff
staff-logs
```

Atau set `STAFF_LOG_CHANNEL_ID` ke ID channel mana pun.

### Supaya tetap 1 pesan setelah restart

Setelah pesan pertama terkirim, bot mencetak di log:

```
[auto-pr-staff-log] pesan baru: 1234567890 — set STAFF_LOG_MESSAGE_ID=1234567890 ...
```

Salin ID itu ke environment variable `STAFF_LOG_MESSAGE_ID`, lalu redeploy. Bot akan me-edit pesan yang sama, bukan mengirim baru.

> Tanpa `STAFF_LOG_MESSAGE_ID`, ID pesan disimpan di `data/auto-pr-staff-log.json`. Kalau filesystem di Railway/Render ephemeral, file itu hilang saat redeploy — makanya env var lebih aman.

### Permission bot di channel itu

- `Send Messages`
- `Embed Links`
- `Read Message History` (untuk ambil pesan lama)

---

## 🔑 Kredensial: pakai akun mana?

Ada **2 token berbeda**, jangan tertukar:

| Token | Untuk | Sudah ada? |
|---|---|---|
| `DISCORD_TOKEN` | Login bot Discord | ✅ sudah di Zomai |
| `GH_TOKEN` | Bikin PR di `zomop/as` | ❌ harus diisi |

### Pilihan akun

**Opsi A — pakai akun utama (`zomop`)**
- Bikin fine-grained PAT dari akun `zomop`.
- PR akan tercatat sebagai author `zomop`.
- Paling simpel.

**Opsi B — pakai akun kedua**
- Akun kedua harus punya **akses tulis** ke `zomop/as` (invite sebagai collaborator).
- Token harus dibuat dari akun kedua.
- PR akan tercatat sebagai author akun kedua.

Cek siapa collaborator:

```bash
gh api repos/zomop/as/collaborators --jq '.[].login'
```

Invite akun kedua (ganti `USERNAME`):

```bash
gh api -X PUT repos/zomop/as/collaborators/USERNAME
```

### Permission token yang disarankan

Pakai **fine-grained personal access token**:

- **Repository access** → Only select repositories → `zomop/as`
- **Permissions**:
  - `Contents` → Read and write
  - `Pull requests` → Read and write
  - `Metadata` → Read-only (wajib, otomatis)

Kalau pakai classic PAT: scope `repo` (lebih luas, kurang disarankan).

### Cara ganti akun nanti (gampang)

1. Bikin token baru dari akun yang mau dipakai.
2. Ganti nilai `GH_TOKEN` di Railway/Render (atau `.env`).
3. Redeploy / restart bot.

Tidak ada perubahan kode. PR lama tetap atas nama akun lama; PR baru pakai akun baru.

> ⚠️ Jangan pernah commit token ke repo. Pakai environment variable.

---

## 🔁 Biar dua repo "saling sana sini" (opsional)

Sekarang:

- **Zomai → `zomop/as`**: Zomai bikin PR di `zomop/as`. ✅
- **`zomop/as` → Zomai**: belum ada. Kalau mau bot Zomai juga memberi tahu kalau ada PR/push di `zomop/as`, tambahkan webhook:

1. Buka `zomop/as` → **Settings → Webhooks → Add webhook**.
2. Isi:
   - **Payload URL**: `https://<domain-bot-zomai>/webhook/github`
   - **Content type**: `application/json`
   - **Secret**: sama dengan `GITHUB_WEBHOOK_SECRET` di env bot
   - **Events**: Pull requests, Pushes
3. Di Discord, jalankan `/setup-github #channel` untuk set channel tujuan notifikasi.

Dengan begitu:
- Zomai bikin PR di `as` → `as` kirim webhook ke Zomai → Zomai post notifikasi di channel GitHub.
- Ditambah staff log auto-PR, semua progress terlihat.

---

## 🧪 Tes

### 1. Tes runner tanpa Discord

```bash
GH_TOKEN=github_pat_xxx AUTO_PR_REPO=zomop/as AUTO_PR_DRY_RUN=true node auto-pr.js
```

Harusnya muncul:

```
[auto-pr] ⚡ mulai: zomop/as · 50% kuota · 30 PR/jam · dry-run=true
[auto-pr] DRY-RUN #1: - Update #N — ...
[auto-pr] selesai: 0 merged, 0 gagal
```

### 2. Tes beneran 1 PR

```bash
GH_TOKEN=github_pat_xxx AUTO_PR_REPO=zomop/as AUTO_PR_COUNT=1 node auto-pr.js
```

Cek di https://github.com/zomop/as/pulls — harus ada PR baru yang merged.

### 3. Cek staff log

Setelah deploy, cek log bot:

```
[auto-pr-staff-log] channel: #staff-log (123...)
[auto-pr-staff-log] pesan baru: 123... — set STAFF_LOG_MESSAGE_ID=...
[auto-pr] ⚡ mulai: zomop/as · 50% kuota · 30 PR/jam · dry-run=false
[auto-pr] ✓ PR #N merged (1 total)
```

Kalau channel tidak ditemukan:

```
[auto-pr-staff-log] channel staff log tidak ditemukan. Set STAFF_LOG_CHANNEL_ID ...
```

→ Set `STAFF_LOG_CHANNEL_ID` atau buat channel bernama `staff-log`.

---

## ⚠️ Peringatan

- **Rate limit bukan satu-satunya risiko.** Membuat PR tanpa henti bisa dianggap spam GitHub. Pakai repo khusus, akun bot, dan jaga `AUTO_PR_MAX_PER_HOUR` rendah.
- **Jangan pakai akun utama** untuk volume besar kalau tidak mau risiko.
- **Jangan commit token** ke repo manapun.
- **Staff log bisa dibaca semua orang** yang punya akses ke channel itu. Jangan taruh token/rahasia di pesan.
- **GitHub ToS**: https://docs.github.com/en/site-policy/github-terms/github-terms-of-service

---

## ❓ FAQ

**Kenapa PR-nya di `zomop/as`, bukan di Zomai?**
Karena `AUTO_PR_REPO=zomop/as`. Repo bot hanya menjalankan script. Kalau mau ganti target, ubah env var itu.

**Bisa pakai akun kedua?**
Bisa, asal akun kedua punya akses tulis ke `zomop/as` dan token-nya dibuat dari akun kedua.

**Ganti akun susah?**
Tidak. Ganti `GH_TOKEN` di env, restart. Selesai.

**Kenapa cuma 1 pesan di staff log?**
Karena pesan tersebut di-edit, bukan dikirim ulang. Edit dibatasi 2,5 detik supaya tidak kena rate limit Discord.

**Videonya apa?**
Link YouTube yang kamu kasih: https://youtu.be/2yJgwwDcgV8?feature=shared — muncul sebagai video player di Discord (content) + tombol **▶️ Video**.
