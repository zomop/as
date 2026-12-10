#!/usr/bin/env node
'use strict';

/**
 * auto-pr-runner.js — jalankan auto-pr.js SEKALI, lalu laporkan tiap progress
 * ke Zomai bot lewat HTTPS. Dijalankan otomatis oleh GitHub Actions:
 *   .github/workflows/auto-pr.yml  (tiap 30 menit + tombol "Run workflow")
 *
 * Alur:
 *   auto-pr.js (bikin + merge PR di zomop/as)
 *      └─ onProgress → auto-pr-runner.js
 *            └─ POST https://<bot>/api/auto-pr-status  (header x-zomai-key)
 *                  └─ Zomai meng-EDIT 1 pesan staff log + video player YouTube
 *
 * Env:
 *   GH_TOKEN / GITHUB_TOKEN       wajib (di Actions: ${{ github.token }})
 *   AUTO_PR_STATUS_URL            wajib kalau mau lapor ke Discord
 *   AUTO_PR_STATUS_KEY            harus sama dengan env AUTO_PR_STATUS_KEY di Vercel
 *   AUTO_PR_REPO                  default zomop/as
 *   AUTO_PR_COUNT                 default 0 (tanpa batas) — di workflow diisi 2
 *   AUTO_PR_RATE_PERCENT          default 50  (persen kuota GitHub)
 *   AUTO_PR_MAX_PER_HOUR          default 30
 *
 * Kalau AUTO_PR_STATUS_URL kosong → jalan tanpa lapor (mode lokal/Testing).
 */

const { startAutoPr, cfg } = require('./auto-pr.js');

const STATUS_URL = String(process.env.AUTO_PR_STATUS_URL || '').trim();
const STATUS_KEY = String(process.env.AUTO_PR_STATUS_KEY || '').trim();
const MIN_GAP_MS = 2500;

// Heartbeat: kirim ulang status ke bot tiap X detik WALAU TIDAK ADA progress baru,
// supaya pesan staff log-nya kelihatan hidup (durasi jalan, timestamp ke-refresh).
// Default 15 detik. Jangan terlalu cepat — Discord membatasi edit pesan yang sama
// (sekitar 5 request / 5 detik per channel); di bawah 5 detik berisiko 429.
const RAW_HB = process.env.AUTO_PR_HEARTBEAT_SEC;
const HEARTBEAT_SEC = RAW_HB === undefined || RAW_HB === '' ? 15 : Number(RAW_HB);
const HEARTBEAT_MS =
  Number.isFinite(HEARTBEAT_SEC) && HEARTBEAT_SEC > 0 ? Math.max(2, HEARTBEAT_SEC) * 1000 : 0;
let heartbeatTimer = null;
const RUN_ID = process.env.GITHUB_RUN_ID || `local-${Date.now()}`;
const REPO = cfg.repo || 'zomop/as';

const GITHUB_API = 'https://api.github.com';
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const log = (msg) => console.log(`[auto-pr-runner] ${msg}`);

function githubHeaders() {
  return {
    Authorization: `Bearer ${cfg.token}`,
    Accept: 'application/vnd.github+json',
    'X-GitHub-Api-Version': '2022-11-28',
    'User-Agent': 'zomop-as-auto-pr/1.0',
  };
}

/**
 * Bersihin branch `auto/pr-*` sisa run sebelumnya.
 * Kalau job dimatikan di tengah iterasi (SIGTERM pas shift ganti), branch-nya
 * nggak sempat kehapus → tanpa ini lama-lama numpuk ratusan branch.
 */
async function cleanupStaleBranches() {
  if (!cfg.token) return;
  try {
    const res = await fetch(`${GITHUB_API}/repos/${cfg.repo}/branches?per_page=100`, {
      headers: githubHeaders(),
    });
    if (!res.ok) return;
    const branches = await res.json();
    const stale = (Array.isArray(branches) ? branches : []).filter((b) =>
      /^auto\/pr-/.test(String(b?.name || ''))
    );
    for (const branch of stale) {
      await fetch(
        `${GITHUB_API}/repos/${cfg.repo}/git/refs/heads/${encodeURIComponent(branch.name)}`,
        { method: 'DELETE', headers: githubHeaders() }
      ).catch(() => {});
    }
    if (stale.length) log(`bersihkan ${stale.length} branch sisa run lama`);
  } catch (error) {
    log(`cleanup branch dilewati: ${error.message}`);
  }
}

// ---------- state yang dikirim ke bot ----------

const state = {
  status: 'Menyiapkan...',
  color: 0x5865f2,
  repo: REPO,
  prNumber: 0,
  prUrl: '',
  merged: 0,
  failed: 0,
  quota: '',
  maxPerHour: cfg.maxPerHour,
  ratePercent: cfg.ratePercent,
  startedAt: Date.now(),
  runId: RUN_ID,
  event: 'start',
};

// ---------- kirim (antre + jeda, biar nggak kena rate limit Discord) ----------

let chain = Promise.resolve();
let lastPostAt = 0;
let lastSignature = '';

function report() {
  const snapshot = { ...state, updatedAt: Date.now() };

  // Jangan kirim ulang kalau tampilannya nggak berubah (mis. beberapa event
  // bertumpuk saat retry GitHub) — tapi status terakhir selalu dikirim.
  const signature = JSON.stringify([
    state.status,
    state.color,
    state.prNumber,
    state.merged,
    state.failed,
    state.quota,
  ]);
  if (signature === lastSignature) return chain;
  lastSignature = signature;

  chain = chain
    .then(() => sleep(Math.max(0, MIN_GAP_MS - (Date.now() - lastPostAt))))
    .then(async () => {
      lastPostAt = Date.now();
      await post(snapshot);
    })
    .catch((error) => log(`lewati laporan gagal: ${error.message}`));
  return chain;
}

async function post(payload) {
  if (!STATUS_URL) {
    log(`status (tanpa URL): ${payload.status}`);
    return false;
  }

  const body = JSON.stringify(payload);
  for (let attempt = 1; attempt <= 3; attempt++) {
    try {
      const res = await fetch(STATUS_URL, {
        method: 'POST',
        headers: {
          'Content-Type': 'application/json',
          'x-zomai-key': STATUS_KEY,
          'User-Agent': 'zomop-as-auto-pr/1.0',
        },
        body,
        signal: AbortSignal.timeout(15000),
      });
      const text = await res.text();
      log(`lapor ke Zomai: HTTP ${res.status} ${text.slice(0, 180)}`);
      if (res.ok) return true;
      if (res.status >= 400 && res.status < 500) return false; // salah kunci → jangan retry
    } catch (error) {
      log(`lapor gagal (${attempt}/3): ${error.message}`);
    }
    await sleep(1500 * attempt);
  }
  return false;
}

// ---------- heartbeat (refresh pesan walau nggak ada progress) ----------

function startHeartbeat() {
  if (HEARTBEAT_MS <= 0) return;
  heartbeatTimer = setInterval(() => {
    state.updatedAt = Date.now();
    lastSignature = ''; // paksa kirim, biar durasi/timestamp di pesan ke-refresh
    report();
  }, HEARTBEAT_MS);
  log(`heartbeat: tiap ${Math.round(HEARTBEAT_MS / 1000)} detik`);
}

function stopHeartbeat() {
  if (heartbeatTimer) clearInterval(heartbeatTimer);
  heartbeatTimer = null;
}

// ---------- mapping event → tampilan ----------

function onProgress(event = {}) {
  switch (event.type) {
    case 'start':
      state.event = 'start';
      state.startedAt = Date.now();
      state.status = `🟢 **Jalan** — maksimal ${event.ratePercent}% kuota GitHub · ${event.maxPerHour || '∞'} PR/jam`;
      state.color = 0x57f287;
      break;

    case 'iteration':
      state.event = 'iteration';
      state.status = `🔄 Iterasi #${event.iteration} — menyiapkan PR...`;
      state.color = 0x5865f2;
      break;

    case 'pr':
      state.event = 'pr';
      state.prNumber = Number(event.prNumber) || state.prNumber;
      state.prUrl = event.prUrl || state.prUrl;
      state.status = `📝 PR #${state.prNumber} dibuat — menunggu merge...`;
      state.color = 0xfee75c;
      break;

    case 'merged':
      state.event = 'merged';
      state.merged = Number(event.merged) || 0;
      state.failed = Number(event.failed) || 0;
      state.prNumber = Number(event.prNumber) || state.prNumber;
      state.prUrl = event.prUrl || state.prUrl;
      state.status = `✅ PR #${state.prNumber} **merged** — total ${state.merged} merged`;
      state.color = 0x57f287;
      break;

    case 'failed':
      state.event = 'failed';
      state.failed = Number(event.failed) || state.failed;
      state.status = `❌ Iterasi #${event.iteration} gagal: ${String(event.error).slice(0, 160)}`;
      state.color = 0xed4245;
      break;

    case 'rate':
      state.event = 'rate';
      state.quota = `${event.remaining}/${event.limit} (${event.percent}%)`;
      state.status = `⏳ Kuota GitHub ${event.percent}% — tunggu ${event.waitSec}s`;
      state.color = 0xfee75c;
      break;

    case 'sleep':
      state.event = 'sleep';
      state.status = event.gap
        ? `⏳ **Jeda antar PR** — PR berikutnya ±${Math.max(1, Math.round(event.seconds / 60))} menit lagi`
        : `⏳ Batas ${event.maxPerHour} PR/jam — tunggu ${event.seconds}s`;
      state.color = 0xfee75c;
      break;

    case 'stop':
      state.event = 'stop';
      state.status = `🏁 **Run selesai** — ${event.merged} merged, ${event.failed} gagal. Run berikutnya otomatis.`;
      state.color = Number(event.failed) > 0 ? 0xed4245 : 0x57f287;
      break;

    default:
      return; // event nggak dikenal → jangan spam laporan
  }

  report();
}

// ---------- mati yang rapi (shift ganti / stop manual) ----------

let stopping = false;
function shutdown(reason) {
  if (stopping) return;
  stopping = true;
  stopHeartbeat();
  state.event = 'shift-end';
  state.status = `⏸ **Shift selesai** (${reason}) — nyambung otomatis ke run berikutnya.`;
  state.color = 0xfee75c;
  lastSignature = ''; // paksa kirim walau statusnya mirip
  log(`stop: ${reason}`);
  report();
  Promise.resolve(chain).finally(() => process.exit(0));
  setTimeout(() => process.exit(0), 8000).unref(); // jaga-jaga kalau Discord lambat
}
process.on('SIGTERM', () => shutdown('SIGTERM'));
process.on('SIGINT', () => shutdown('SIGINT'));

// ---------- main ----------

(async () => {
  if (!STATUS_URL) {
    log('AUTO_PR_STATUS_URL kosong — jalan tanpa lapor ke Discord');
  }
  if (!cfg.token) {
    state.status = '❌ GH_TOKEN / GITHUB_TOKEN kosong — auto-PR tidak bisa jalan.';
    state.color = 0xed4245;
    await report();
    await chain;
    process.exit(1);
  }

  log(`mulai run ${RUN_ID} → ${REPO} (lapor: ${STATUS_URL ? 'aktif' : 'mati'})`);
  await cleanupStaleBranches();
  startHeartbeat();
  await startAutoPr({ onProgress });
  stopHeartbeat();
  await chain; // pastikan laporan terakhir sudah terkirim
  log('selesai');
  process.exit(0);
})().catch((error) => {
  console.error('[auto-pr-runner] fatal:', error.message);
  process.exit(1);
});
