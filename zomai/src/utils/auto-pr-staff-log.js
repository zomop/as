'use strict';

/**
 * auto-pr-staff-log.js — SATU pesan "staff log" untuk auto-PR, selalu di-edit.
 *
 * Kenapa versi REST (fetch murni, tanpa discord.js)?
 *   Supaya file yang sama bisa dipakai di dua tempat:
 *     1. api/auto-pr-status.js      → Vercel serverless (dipanggil GitHub Actions)
 *     2. src/events/auto-pr-ready.js → bot gateway (Discord ClientReady)
 *
 * Perilaku:
 *   - Cari channel: payload.channelId → env STAFF_LOG_CHANNEL_ID / AUTO_PR_CHANNEL_ID
 *     → channel bernama staff-log / stafflog / staff_log / log-staff / staff-logs.
 *   - Cari pesan lama milik bot dengan judul embed "⚙️ Auto PR — Staff Log".
 *     Kalau ada → EDIT pesan itu. Kalau tidak → kirim sekali.
 *   - Content pesan = URL YouTube → Discord langsung nampilkan video player.
 *
 * Butuh permission bot: SendMessages, ReadMessageHistory.
 */

const API = process.env.DISCORD_API_BASE || 'https://discord.com/api/v10';
const YOUTUBE_URL =
  process.env.AUTO_PR_YOUTUBE_URL || 'https://youtu.be/2yJgwwDcgV8?feature=shared';
const TITLE = '⚙️ Auto PR — Staff Log';
const CHANNEL_NAMES = ['staff-log', 'stafflog', 'staff_log', 'log-staff', 'staff-logs'];
const MAX_SEARCH = 50; // scan 50 pesan terakhir (lebih dari cukup, murah)

let botId = '';
let channelCache = '';

const token = () => String(process.env.DISCORD_TOKEN || '').trim();

function headers(extra) {
  return {
    Authorization: `Bot ${token()}`,
    'Content-Type': 'application/json',
    'User-Agent': 'ZomaiBot/1.0 (auto-pr)',
    ...(extra || {}),
  };
}

function discordError(res, body) {
  let detail = '';
  try {
    const j = JSON.parse(body);
    detail = j?.code ? `code ${j.code}` : '';
    if (j?.message) detail += ` ${j.message}`;
  } catch {
    detail = String(body || '').slice(0, 200);
  }
  return new Error(`Discord ${res.status}${detail ? ` — ${detail}` : ''}`);
}

async function discord(method, path, body) {
  const res = await fetch(API + path, {
    method,
    headers: headers(),
    body: body ? JSON.stringify(body) : undefined,
  });
  const text = await res.text();
  if (!res.ok) throw discordError(res, text);
  let json = null;
  try {
    json = JSON.parse(text);
  } catch {
    json = null;
  }
  return json;
}

// ---------- channel ----------

async function getBotId() {
  if (botId) return botId;
  const me = await discord('GET', '/users/@me');
  botId = me?.id || '';
  return botId;
}

async function findChannelId(explicit) {
  const fromPayload = String(explicit || '').trim();
  if (/^\d{15,25}$/.test(fromPayload)) return fromPayload;

  const fromEnv = String(
    process.env.STAFF_LOG_CHANNEL_ID || process.env.AUTO_PR_CHANNEL_ID || ''
  ).trim();
  if (/^\d{15,25}$/.test(fromEnv)) return fromEnv;

  if (channelCache) return channelCache;

  const guilds = (await discord('GET', '/users/@me/guilds').catch(() => null)) || [];
  for (const guild of Array.isArray(guilds) ? guilds : []) {
    const channels = (await discord('GET', `/guilds/${guild.id}/channels`).catch(() => null)) || [];
    const found = (Array.isArray(channels) ? channels : []).find(
      (c) => c && c.type === 0 && CHANNEL_NAMES.includes(String(c.name).toLowerCase())
    );
    if (found) {
      channelCache = found.id;
      return channelCache;
    }
  }
  return '';
}

// ---------- render ----------

function durationText(startedAt) {
  const start = Number(startedAt);
  if (!Number.isFinite(start) || start <= 0) return '—';
  const ms = Math.max(0, Date.now() - start);
  const h = Math.floor(ms / 3600000);
  const m = Math.floor((ms % 3600000) / 60000);
  const s = Math.floor((ms % 60000) / 1000);
  if (h) return `${h}h ${m}m`;
  if (m) return `${m}m ${s}s`;
  return `${s}s`;
}

function intervalText(maxPerHour) {
  const n = Number(maxPerHour);
  if (!Number.isFinite(n) || n <= 0) return '∞ (tanpa batas)';
  const sec = Math.round(3600 / n);
  if (sec >= 60) return `± ${Math.ceil(sec / 60)} menit`;
  return `± ${sec} detik`;
}

function prText(p) {
  const number = Number(p.prNumber);
  if (!number) return '—';
  const url = p.prUrl || `https://github.com/${p.repo || 'zomop/as'}/pull/${number}`;
  return `[#${number}](${url})`;
}

function buildEmbed(p) {
  const repo = String(p.repo || 'zomop/as');
  return {
    title: TITLE,
    description: String(p.status || 'Menunggu progress...').slice(0, 2000),
    color: Number(p.color) || 0x5865f2,
    fields: [
      { name: '📦 Repo', value: `\`${repo}\``, inline: true },
      { name: '🔀 PR terakhir', value: prText(p), inline: true },
      { name: '✅ Merged', value: String(Number(p.merged) || 0), inline: true },
      { name: '❌ Gagal', value: String(Number(p.failed) || 0), inline: true },
      { name: '📊 Kuota GitHub', value: String(p.quota || '—'), inline: true },
      { name: '⏱️ Durasi run', value: durationText(p.startedAt), inline: true },
      { name: '⏭️ Interval', value: intervalText(p.maxPerHour), inline: true },
      {
        name: '🎬 Video',
        value: `[▶ Putar video ini](${YOUTUBE_URL}) — player juga muncul di atas pesan`,
        inline: false,
      },
    ],
    footer: {
      text: `Zomai Auto PR • 1 pesan, selalu di-update${p.runId ? ` • run ${p.runId}` : ''}`,
    },
    timestamp: new Date().toISOString(),
  };
}

function buildComponents(p) {
  const repo = String(p.repo || 'zomop/as');
  return [
    {
      type: 1,
      components: [
        { type: 2, style: 5, label: '▶️ Video', url: YOUTUBE_URL },
        { type: 2, style: 5, label: '📦 Repo', url: `https://github.com/${repo}` },
        ...(Number(p.prNumber)
          ? [
              {
                type: 2,
                style: 5,
                label: `🔀 PR #${Number(p.prNumber)}`,
                url:
                  p.prUrl ||
                  `https://github.com/${repo}/pull/${Number(p.prNumber)}`,
              },
            ]
          : []),
      ],
    },
  ];
}

// ---------- upsert ----------

async function findStatusMessage(channelId) {
  const mine = await getBotId();
  const messages = await discord('GET', `/channels/${channelId}/messages?limit=${MAX_SEARCH}`);
  if (!Array.isArray(messages)) return null;
  return (
    messages.find(
      (m) =>
        m &&
        m.author &&
        m.author.id === mine &&
        Array.isArray(m.embeds) &&
        m.embeds.some((e) => e && e.title === TITLE)
    ) || null
  );
}

async function upsertAutoPrStatus(payload = {}) {
  if (!token()) throw new Error('DISCORD_TOKEN kosong');

  const channelId = await findChannelId(payload.channelId);
  if (!channelId) {
    throw new Error(
      'Channel staff log tidak ditemukan — set STAFF_LOG_CHANNEL_ID atau buat channel bernama staff-log'
    );
  }

  const existing = await findStatusMessage(channelId);
  const body = {
    content: YOUTUBE_URL, // URL di content → Discord render video player
    embeds: [buildEmbed(payload)],
    components: buildComponents(payload),
    allowed_mentions: { parse: [] },
  };

  if (existing) {
    const edited = await discord(
      'PATCH',
      `/channels/${channelId}/messages/${existing.id}`,
      body
    );
    return { action: 'edited', messageId: edited?.id || existing.id, channelId };
  }

  const created = await discord('POST', `/channels/${channelId}/messages`, body);
  return { action: 'created', messageId: created?.id || '', channelId };
}

module.exports = {
  upsertAutoPrStatus,
  buildEmbed,
  buildComponents,
  findChannelId,
  TITLE,
  YOUTUBE_URL,
};
