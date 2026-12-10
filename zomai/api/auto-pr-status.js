/**
 * /api/auto-pr-status — status auto-PR dari GitHub Actions → SATU pesan staff log.
 *
 * Dipanggil oleh workflow `zomop/as/.github/workflows/auto-pr.yml` setiap kali
 * ada progress (mulai, PR dibuat, merged, gagal, kuota, selesai).
 *
 * Method : POST
 * Auth   : header `x-zomai-key` harus sama dengan env AUTO_PR_STATUS_KEY
 *          (kalau env-nya belum diset, endpoint mati total — fail closed)
 * Channel: ?channel=<ID> (opsional) → env STAFF_LOG_CHANNEL_ID → cari channel
 *          bernama staff-log / stafflog / staff_log / log-staff / staff-logs
 *
 * Body (JSON, semua opsional kecuali `status`):
 *   { status, color, repo, prNumber, prUrl, merged, failed, quota,
 *     maxPerHour, startedAt, runId, channelId }
 *
 * Balasan: { ok, action: "created"|"edited", messageId, channelId }
 */
'use strict';

const crypto = require('crypto');
const { upsertAutoPrStatus } = require('../src/utils/auto-pr-staff-log');

const MAX_PER_MINUTE = 30;
const RATE = { start: 0, count: 0 };

function sendJson(res, code, obj) {
  if (res.headersSent) return;
  res.statusCode = code;
  res.setHeader('Content-Type', 'application/json; charset=utf-8');
  res.end(JSON.stringify(obj));
}

function readRawBody(req) {
  return new Promise((resolve, reject) => {
    if (req.body && typeof req.body === 'object') return resolve(JSON.stringify(req.body));
    if (typeof req.body === 'string') return resolve(req.body);
    if (!req.readable) return resolve('');
    const chunks = [];
    req.on('data', (c) => chunks.push(c));
    req.on('end', () => resolve(Buffer.concat(chunks).toString('utf8')));
    req.on('error', reject);
  });
}

function rateLimited() {
  const now = Date.now();
  if (now - RATE.start > 60_000) {
    RATE.start = now;
    RATE.count = 0;
  }
  RATE.count += 1;
  return RATE.count > MAX_PER_MINUTE;
}

function safeKey() {
  return String(process.env.AUTO_PR_STATUS_KEY || '').trim();
}

function timingSafeEqualString(a, b) {
  const ba = Buffer.from(String(a));
  const bb = Buffer.from(String(b));
  if (ba.length !== bb.length) return false;
  return crypto.timingSafeEqual(ba, bb);
}

async function handle(req, res) {
  if (req.method !== 'POST') return sendJson(res, 405, { error: 'Method not allowed' });

  const key = safeKey();
  if (!key) {
    return sendJson(res, 503, {
      ok: false,
      error: 'AUTO_PR_STATUS_KEY belum diset di Vercel — endpoint ini dimatikan.',
    });
  }

  const given = req.headers['x-zomai-key'] || req.headers['x-auto-pr-key'] || '';
  if (!given || !timingSafeEqualString(given, key)) {
    return sendJson(res, 401, { ok: false, error: 'Kunci salah' });
  }
  if (rateLimited()) return sendJson(res, 429, { ok: false, error: 'Terlalu sering' });

  let payload;
  try {
    const raw = await readRawBody(req);
    payload = raw ? JSON.parse(raw) : {};
  } catch {
    return sendJson(res, 400, { ok: false, error: 'JSON tidak valid' });
  }
  if (!payload || typeof payload !== 'object' || Array.isArray(payload)) {
    return sendJson(res, 400, { ok: false, error: 'Body harus object' });
  }
  if (!String(payload.status || '').trim()) {
    return sendJson(res, 400, { ok: false, error: 'status wajib diisi' });
  }

  // ?channel=<ID> boleh dipakai untuk override (dipakai workflow `as`)
  let channelId = payload.channelId;
  try {
    const q = Object.fromEntries(new URL(req.url || '/', 'http://x').searchParams.entries());
    if (/^\d{15,25}$/.test(String(q.channel || ''))) channelId = q.channel;
  } catch {
    // url tidak standar → pakai payload saja
  }

  const result = await upsertAutoPrStatus({ ...payload, channelId });
  console.log(`[auto-pr-status] ${result.action} message=${result.messageId} channel=${result.channelId} event=${payload.event || '-'}`);
  return sendJson(res, 200, { ok: true, ...result });
}

module.exports = async (req, res) => {
  try {
    return await handle(req, res);
  } catch (e) {
    console.error('[auto-pr-status] fatal:', e.message);
    return sendJson(res, 502, { ok: false, error: String(e.message || e).slice(0, 300) });
  }
};
