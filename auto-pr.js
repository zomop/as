#!/usr/bin/env node
'use strict';

/**
 * auto-pr.js — PR otomatis 24/7 untuk Discord bot (Node.js 18+).
 *
 * Tidak butuh bash, curl, git, atau gh. Cuma Node.js + fetch + GitHub API.
 * Bisa langsung ditanam di repo bot Discord (mis. zomop/Zomai) dan jalan
 * berbarengan dengan bot, atau dijalankan sendiri: node auto-pr.js
 *
 * ====== CARA PAKAI ======
 *   1) Salin file ini ke repo bot (mis. src/utils/auto-pr.js).
 *   2) Di src/index.js tambahkan:
 *        if (process.env.AUTO_PR_ENABLED === 'true') {
 *          require('./utils/auto-pr').startAutoPr();
 *        }
 *   3) Set environment variable di Railway/Render:
 *        AUTO_PR_ENABLED=true
 *        GH_TOKEN=ghp_xxx
 *        AUTO_PR_REPO=zomop/as
 *        AUTO_PR_RATE_PERCENT=50      # pakai maksimal 50% kuota GitHub
 *        AUTO_PR_MAX_PER_HOUR=30      # maksimal 30 PR per jam (0 = tanpa batas)
 *
 * Atau jalankan langsung:
 *   GH_TOKEN=ghp_xxx AUTO_PR_REPO=zomop/as node auto-pr.js
 *
 * ====== KENAPA TIDAK KENA LIMIT ======
 *   - Sequential (tidak paralel), jeda minimal 1 detik antar request.
 *   - AUTO_PR_RATE_PERCENT: kalau sisa kuota sudah <= X% dari limit,
 *     script tidur sampai kuota reset (x-ratelimit-reset).
 *   - AUTO_PR_MAX_PER_HOUR: batas PR per jam, biar tidak dianggap spam.
 *   - 403/429 otomatis dibaca Retry-After / x-ratelimit-reset, lalu retry.
 *
 * ====== AUTO SOLVE KONFLIK ======
 *   Kalau merge gagal (main berubah / branch kedaluwarsa):
 *     1. Ambil main terbaru.
 *     2. Pindahkan branch ke main terbaru (PATCH git/refs, PR tetap terbuka).
 *     3. Tulis ulang file di atasnya.
 *     4. Merge ulang (maksimal 3x).
 *
 * PERINGATAN: membuat PR tanpa henti bisa dianggap spam oleh GitHub.
 * Pakai repo khusus, jangan pakai akun utama, dan jaga RATE_PERCENT rendah.
 */

const API = 'https://api.github.com';

function num(value, fallback) {
  const n = Number(value);
  return Number.isFinite(n) ? n : fallback;
}

const cfg = {
  repo: process.env.AUTO_PR_REPO || 'zomop/as',
  file: process.env.AUTO_PR_FILE || 'AUTO_PR_LOG.md',
  base: process.env.AUTO_PR_BASE || 'main',
  // Token: pakai PAT milik owner (AUTO_PR_GH_TOKEN) kalau ada → PR/commit atas nama dia.
  // Kalau nggak ada, jatuh ke GITHUB_TOKEN (PR jadi atas nama github-actions[bot]).
  token: process.env.AUTO_PR_GH_TOKEN || process.env.GH_TOKEN || process.env.GITHUB_TOKEN || '',
  ratePercent: num(process.env.AUTO_PR_RATE_PERCENT, 50),
  maxPerHour: num(process.env.AUTO_PR_MAX_PER_HOUR, 30),
  minGapMs: num(process.env.AUTO_PR_MIN_GAP_MS, 1000),
  gapMs: num(process.env.AUTO_PR_GAP_SEC, 0) * 1000, // jeda antar iterasi (0 = secepatnya)
  count: num(process.env.AUTO_PR_COUNT, 0), // 0 = tanpa batas
  dryRun: process.env.AUTO_PR_DRY_RUN === 'true',
  mergeMethod: process.env.AUTO_PR_MERGE_METHOD || 'merge',
  // Identitas author commit — MESTI email yang terverifikasi di akun GitHub,
  // biar commit-nya nyambung ke profil (bukan avatar default).
  authorName: process.env.AUTO_PR_AUTHOR_NAME || 'zomop',
  authorEmail: process.env.AUTO_PR_AUTHOR_EMAIL || 'zomop@users.noreply.github.com',
};

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const log = (msg) => console.log(`[auto-pr] ${msg}`);

// ---------- state ----------
let rl = { limit: 0, remaining: 0, reset: 0 };
let lastRequest = 0;
let mainSha = '';
let cache = { ok: false, blob: '', content: '' };
let stats = { merged: 0, failed: 0, started: Date.now() };
let hourStart = Date.now();
let hourCount = 0;
let running = false;
let onProgress = null;

function progress(type, data = {}) {
  if (typeof onProgress === 'function') {
    try {
      onProgress({ type, ...data, at: Date.now() });
    } catch {
      // error UI tidak boleh mematikan auto-pr
    }
  }
}

// ---------- rate limit ----------
function parseRateHeaders(headers) {
  const limit = Number(headers.get('x-ratelimit-limit'));
  const remaining = Number(headers.get('x-ratelimit-remaining'));
  const reset = Number(headers.get('x-ratelimit-reset'));
  if (Number.isFinite(limit) && limit > 0) rl.limit = limit;
  if (Number.isFinite(remaining)) rl.remaining = remaining;
  if (Number.isFinite(reset)) rl.reset = reset;
}

async function throttle() {
  // jaga jeda minimal antar request (secondary rate limit GitHub)
  const since = Date.now() - lastRequest;
  if (lastRequest && since < cfg.minGapMs) await sleep(cfg.minGapMs - since);

  // pakai maksimal RATE_PERCENT% dari kuota per jam
  if (rl.limit > 0 && cfg.ratePercent > 0) {
    const threshold = Math.floor((rl.limit * (100 - cfg.ratePercent)) / 100);
    if (rl.remaining <= threshold) {
      const waitSec = Math.max(5, Math.ceil(rl.reset - Date.now() / 1000) + 5);
      log(`⏳ kuota ${rl.remaining}/${rl.limit} ≤ ${cfg.ratePercent}% — tunggu ${waitSec}s`);
      progress('rate', {
        limit: rl.limit,
        remaining: rl.remaining,
        percent: rl.limit ? Math.round(((rl.limit - rl.remaining) * 100) / rl.limit) : 0,
        waitSec,
      });
      await sleep(waitSec * 1000);
      rl.remaining = rl.limit; // anggap kuota sudah reset
    }
  }
  lastRequest = Date.now();
}

function isRateLimited(res, text) {
  if (res.status === 429) return true;
  if (res.status !== 403) return false;
  return rl.remaining === 0 || /rate limit/i.test(text);
}

function waitAfter(res) {
  const retryAfter = Number(res.headers.get('retry-after'));
  if (Number.isFinite(retryAfter) && retryAfter > 0) return retryAfter;
  if (rl.reset) return Math.max(5, rl.reset - Math.floor(Date.now() / 1000) + 5);
  return 60;
}

// author/committer commit — dipakai di semua PUT /contents
function gitAuthor() {
  return { name: cfg.authorName, email: cfg.authorEmail };
}

async function api(method, apiPath, body, retry = 0) {
  await throttle();
  const res = await fetch(API + apiPath, {
    method,
    headers: {
      Authorization: `Bearer ${cfg.token}`,
      Accept: 'application/vnd.github+json',
      'X-GitHub-Api-Version': '2022-11-28',
      ...(body ? { 'Content-Type': 'application/json' } : {}),
    },
    body: body ? JSON.stringify(body) : undefined,
  });
  const text = await res.text();
  parseRateHeaders(res.headers);

  if (isRateLimited(res, text) && retry < 3) {
    const wait = waitAfter(res);
    log(`⚠ rate limit (HTTP ${res.status}) — tunggu ${wait}s`);
    progress('rate', {
      limit: rl.limit,
      remaining: rl.remaining,
      percent: rl.limit ? Math.round(((rl.limit - rl.remaining) * 100) / rl.limit) : 0,
      waitSec: wait,
    });
    await sleep(wait * 1000);
    return api(method, apiPath, body, retry + 1);
  }

  let data = {};
  try {
    data = text ? JSON.parse(text) : {};
  } catch {
    data = {};
  }
  return { ok: res.ok, status: res.status, data };
}

// ---------- log file ----------
function brief(data) {
  try {
    return JSON.stringify(data || {}).slice(0, 200);
  } catch {
    return String(data).slice(0, 200);
  }
}

function nextNumber(content) {
  const matches = content.match(/^- Update #(\d+)/gm) || [];
  return matches.length + 1;
}

function buildContent(old, number) {
  const line = `- Update #${number} — ${new Date().toISOString()}`;
  if (old) return `${old.replace(/\n+$/, '')}\n${line}\n`;
  return `# Auto PR Log\n\n${line}\n`;
}

function decodeContent(data) {
  return Buffer.from(data.content || '', 'base64').toString('utf8');
}

// ---------- satu iterasi ----------
async function runOne(iteration) {
  const branch = `auto/pr-${iteration}-${Date.now()}-${process.pid}`;

  // 1) SHA main terbaru (cache dari merge sebelumnya)
  if (!mainSha) {
    const r = await api('GET', `/repos/${cfg.repo}/git/ref/heads/${cfg.base}`);
    if (!r.ok) throw new Error(`ambil ${cfg.base} gagal (HTTP ${r.status}): ${brief(r.data)}`);
    mainSha = r.data.object.sha;
  }

  // 2) isi file lama (cache setelah PR merged)
  let blob = '';
  let old = '';
  if (cache.ok) {
    blob = cache.blob;
    old = cache.content;
  } else {
    const r = await api(
      'GET',
      `/repos/${cfg.repo}/contents/${encodeURIComponent(cfg.file)}?ref=${cfg.base}`
    );
    if (r.ok) {
      blob = r.data.sha;
      old = decodeContent(r.data);
    }
  }

  const number = nextNumber(old);
  const content = buildContent(old, number);

  if (cfg.dryRun) {
    log(`DRY-RUN #${iteration}: ${content.trim().split('\n').pop()}`);
    cache = { ok: true, blob: '', content }; // simulasi supaya nomor urut lanjut
    return null;
  }

  // 3) buat branch dari main terbaru
  let r = await api('POST', `/repos/${cfg.repo}/git/refs`, {
    ref: `refs/heads/${branch}`,
    sha: mainSha,
  });
  if (!r.ok) {
    r = await api('PATCH', `/repos/${cfg.repo}/git/refs/heads/${branch}`, {
      sha: mainSha,
      force: true,
    });
  }

  // 4) tulis file ke branch
  const body = {
    message: `auto: update #${number}`,
    content: Buffer.from(content).toString('base64'),
    branch,
    author: gitAuthor(),
    committer: gitAuthor(),
  };
  if (blob) body.sha = blob;

  let p = await api('PUT', `/repos/${cfg.repo}/contents/${encodeURIComponent(cfg.file)}`, body);

  // kalau cache basi (blob sha tidak cocok), ambil ulang lalu coba lagi
  if (!p.ok && cache.ok) {
    cache.ok = false;
    const c = await api(
      'GET',
      `/repos/${cfg.repo}/contents/${encodeURIComponent(cfg.file)}?ref=${cfg.base}`
    );
    blob = c.ok ? c.data.sha : '';
    old = c.ok ? decodeContent(c.data) : '';
    const content2 = buildContent(old, number);
    const body2 = {
      message: `auto: update #${number}`,
      content: Buffer.from(content2).toString('base64'),
      branch,
      author: gitAuthor(),
      committer: gitAuthor(),
    };
    if (blob) body2.sha = blob;
    p = await api('PUT', `/repos/${cfg.repo}/contents/${encodeURIComponent(cfg.file)}`, body2);
  }
  if (!p.ok) throw new Error(`commit gagal (HTTP ${p.status}): ${brief(p.data)}`);
  cache = { ok: true, blob: p.data.content?.sha || '', content };

  // 5) buat PR
  const pr = await api('POST', `/repos/${cfg.repo}/pulls`, {
    title: `auto: update #${number}`,
    body: `PR otomatis update #${number} — dibuat ${new Date().toISOString()}`,
    head: branch,
    base: cfg.base,
  });
  if (!pr.ok) {
    // jangan nyimpan sampah: hapus branch yang gagal dijadikan PR
    api('DELETE', `/repos/${cfg.repo}/git/refs/heads/${branch}`).catch(() => {});
    throw new Error(`buat PR gagal (HTTP ${pr.status}): ${brief(pr.data)}`);
  }
  const prNumber = pr.data.number;
  const prUrl = pr.data.html_url || `https://github.com/${cfg.repo}/pull/${prNumber}`;
  progress('pr', { prNumber, prUrl, number, title: pr.data.title });

  // 6) merge + auto solve konflik (maks 3x)
  let merged = false;
  let mergeErr = '';
  for (let attempt = 1; attempt <= 3; attempt++) {
    const m = await api('PUT', `/repos/${cfg.repo}/pulls/${prNumber}/merge`, {
      merge_method: cfg.mergeMethod,
    });
    if (m.ok) {
      merged = true;
      mainSha = m.data.sha || mainSha;
      break;
    }

    mergeErr = `HTTP ${m.status}: ${brief(m.data)}`;
    log(`merge belum berhasil (HTTP ${m.status}) — selesaikan konflik...`);
    const ref = await api('GET', `/repos/${cfg.repo}/git/ref/heads/${cfg.base}`);
    if (ref.ok) {
      mainSha = ref.data.object.sha;
      await api('PATCH', `/repos/${cfg.repo}/git/refs/heads/${branch}`, {
        sha: mainSha,
        force: true,
      });
      const c = await api(
        'GET',
        `/repos/${cfg.repo}/contents/${encodeURIComponent(cfg.file)}?ref=${cfg.base}`
      );
      let b = '';
      let o = '';
      if (c.ok) {
        b = c.data.sha;
        o = decodeContent(c.data);
      }
      const n2 = nextNumber(o);
      const c2 = buildContent(o, n2);
      const body2 = {
        message: `auto: update #${n2}`,
        content: Buffer.from(c2).toString('base64'),
        branch,
        author: gitAuthor(),
        committer: gitAuthor(),
      };
      if (b) body2.sha = b;
      const p2 = await api('PUT', `/repos/${cfg.repo}/contents/${encodeURIComponent(cfg.file)}`, body2);
      cache = { ok: true, blob: p2.data.content?.sha || '', content: c2 };
    }
    await sleep(1000);
  }

  // 7) hapus branch (fire and forget)
  api('DELETE', `/repos/${cfg.repo}/git/refs/heads/${branch}`).catch(() => {});

  if (!merged) throw new Error(`merge gagal (PR #${prNumber}): ${mergeErr || 'unknown'}`);
  return { prNumber, prUrl };
}

// ---------- batas PR per jam ----------
async function enforceMaxPerHour() {
  if (cfg.maxPerHour <= 0) return;
  const now = Date.now();
  if (now - hourStart >= 3600000) {
    hourStart = now;
    hourCount = 0;
  }
  if (hourCount >= cfg.maxPerHour) {
    const waitSec = Math.ceil((3600000 - (now - hourStart)) / 1000) + 1;
    log(`⏳ batas ${cfg.maxPerHour} PR/jam tercapai — tunggu ${waitSec}s`);
    progress('sleep', { seconds: waitSec, maxPerHour: cfg.maxPerHour });
    await sleep(waitSec * 1000);
    hourStart = Date.now();
    hourCount = 0;
  }
}

// ---------- loop utama ----------
async function startAutoPr(options = {}) {
  if (running) return;
  if (!cfg.token) {
    log('AUTO_PR_GH_TOKEN / GH_TOKEN / GITHUB_TOKEN kosong — auto-pr tidak jalan');
    return;
  }
  onProgress = typeof options.onProgress === 'function' ? options.onProgress : null;
  running = true;
  log(
    `⚡ mulai: ${cfg.repo} · ${cfg.ratePercent}% kuota · ` +
      `${cfg.maxPerHour || '∞'} PR/jam · dry-run=${cfg.dryRun}`
  );
  progress('start', {
    repo: cfg.repo,
    ratePercent: cfg.ratePercent,
    maxPerHour: cfg.maxPerHour,
  });

  let i = 0;
  try {
    while (running) {
      i++;
      if (cfg.count > 0 && i > cfg.count) break;

      progress('iteration', {
        iteration: i,
        merged: stats.merged,
        failed: stats.failed,
      });
      await enforceMaxPerHour();
      try {
        const result = await runOne(i);
        if (result) {
          stats.merged++;
          hourCount++;
          progress('merged', {
            prNumber: result.prNumber,
            prUrl: result.prUrl,
            merged: stats.merged,
            failed: stats.failed,
          });
          log(`✓ PR #${result.prNumber} merged (${stats.merged} total)`);
        }
      } catch (error) {
        stats.failed++;
        progress('failed', {
          iteration: i,
          error: error.message,
          merged: stats.merged,
          failed: stats.failed,
        });
        log(`✗ iterasi ${i} gagal: ${error.message}`);
        await sleep(5000);
      }
      await sleep(1000);

      // Jeda antar iterasi — biar PR-nya merata (mis. 120 detik = ±30 PR/jam),
      // bukan ngebut 30 PR dalam 3 menit lalu tidur hampir 1 jam.
      if (cfg.gapMs > 0) {
        progress('sleep', { seconds: Math.round(cfg.gapMs / 1000), maxPerHour: cfg.maxPerHour, gap: true });
        await sleep(cfg.gapMs);
      }
    }
  } finally {
    running = false;
    progress('stop', { merged: stats.merged, failed: stats.failed });
    log(`selesai: ${stats.merged} merged, ${stats.failed} gagal`);
  }
}

function stopAutoPr() {
  running = false;
}

module.exports = { startAutoPr, stopAutoPr, cfg };

// Hanya jalan kalau dieksekusi langsung: `node auto-pr.js`.
// Kalau di-require bot Discord, bot yang memanggil startAutoPr().
if (require.main === module) {
  startAutoPr().catch((error) => {
    log(`fatal: ${error.message}`);
    process.exit(1);
  });
}
