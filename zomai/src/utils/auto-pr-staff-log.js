'use strict';

/**
 * auto-pr-staff-log.js — kirim 1 pesan "staff log" yang DI-EDIT tiap progress.
 *
 * - Cari channel: env STAFF_LOG_CHANNEL_ID, atau channel bernama
 *   staff-log / stafflog / staff_log / log-staff / staff-logs.
 * - Pesan pertama dikirim sekali, lalu selalu di-edit (bukan spam pesan baru).
 * - Isi: repo, PR terakhir, merged, gagal, kuota GitHub, uptime, kecepatan,
 *   interval, dan link video YouTube (biar muncul video player di Discord).
 * - Simpan ID pesan di data/auto-pr-staff-log.json supaya setelah restart
 *   tetap pakai pesan yang sama. Bisa juga set STAFF_LOG_MESSAGE_ID manual.
 *
 * Butuh permission bot: SendMessages, ReadMessageHistory (untuk fetch pesan).
 */

const fs = require('fs');
const path = require('path');
const {
  EmbedBuilder,
  ActionRowBuilder,
  ButtonBuilder,
  ButtonStyle,
} = require('discord.js');

const YOUTUBE_URL =
  process.env.AUTO_PR_YOUTUBE_URL || 'https://youtu.be/2yJgwwDcgV8?feature=shared';
const DATA_FILE = path.join(__dirname, '..', '..', 'data', 'auto-pr-staff-log.json');
const EDIT_COOLDOWN_MS = 2500;

let clientRef = null;
let channel = null;
let message = null;
let latest = null;
let lastEdit = 0;
let editTimer = null;

function loadState() {
  try {
    return JSON.parse(fs.readFileSync(DATA_FILE, 'utf8'));
  } catch {
    return {};
  }
}

function saveState() {
  try {
    fs.mkdirSync(path.dirname(DATA_FILE), { recursive: true });
    fs.writeFileSync(
      DATA_FILE,
      JSON.stringify({ channelId: channel?.id || '', messageId: message?.id || '' })
    );
  } catch {
    // filesystem mungkin read-only; tidak fatal
  }
}

async function findChannel(client) {
  const id = String(process.env.STAFF_LOG_CHANNEL_ID || '').trim();
  if (id) {
    const ch = client.channels.cache.get(id) || (await client.channels.fetch(id).catch(() => null));
    if (ch && typeof ch.isTextBased === 'function' && ch.isTextBased()) return ch;
  }

  const names = ['staff-log', 'stafflog', 'staff_log', 'log-staff', 'staff-logs'];
  for (const guild of client.guilds.cache.values()) {
    const ch = guild.channels.cache.find(
      (c) =>
        typeof c.isTextBased === 'function' &&
        c.isTextBased() &&
        names.includes(c.name.toLowerCase())
    );
    if (ch) return ch;
  }
  return null;
}

function uptimeText(started) {
  if (!started) return '—';
  const ms = Math.max(0, Date.now() - started);
  const h = Math.floor(ms / 3600000);
  const m = Math.floor((ms % 3600000) / 60000);
  const s = Math.floor((ms % 60000) / 1000);
  if (h) return `${h}h ${m}m`;
  if (m) return `${m}m ${s}s`;
  return `${s}s`;
}

function buildEmbed() {
  const d = latest || {};
  const elapsed = d.started ? Date.now() - d.started : 0;
  const mins = Math.max(1, Math.floor(elapsed / 60000));
  const speed = d.merged ? `${(d.merged / mins).toFixed(1)} PR/menit` : '—';
  const interval = d.maxPerHour > 0 ? `± ${Math.ceil(3600 / d.maxPerHour / 60)} menit` : '∞';
  const prText = d.prNumber
    ? `[#${d.prNumber}](${d.prUrl || `https://github.com/${d.repo || 'zomop/as'}/pull/${d.prNumber}`})`
    : '—';

  return new EmbedBuilder()
    .setTitle('⚙️ Auto PR — Staff Log')
    .setDescription(d.status || 'Menunggu progress...')
    .setColor(d.color ?? 0x5865f2)
    .addFields(
      { name: '📦 Repo', value: `\`${d.repo || 'zomop/as'}\``, inline: true },
      { name: '🔀 PR terakhir', value: prText, inline: true },
      { name: '✅ Merged', value: String(d.merged ?? 0), inline: true },
      { name: '❌ Gagal', value: String(d.failed ?? 0), inline: true },
      { name: '📊 Kuota GitHub', value: d.quota || '—', inline: true },
      { name: '⏱️ Uptime', value: uptimeText(d.started), inline: true },
      { name: '📈 Kecepatan', value: speed, inline: true },
      { name: '⏭️ Interval', value: interval, inline: true },
      { name: '🎬 Video', value: `[▶ Tonton di YouTube](${YOUTUBE_URL})`, inline: false }
    )
    .setFooter({ text: 'Zomai Auto PR • 1 pesan, selalu di-update' })
    .setTimestamp(new Date());
}

function buildRow() {
  return new ActionRowBuilder().addComponents(
    new ButtonBuilder().setLabel('▶️ Video').setStyle(ButtonStyle.Link).setURL(YOUTUBE_URL),
    new ButtonBuilder()
      .setLabel('📦 Repo')
      .setStyle(ButtonStyle.Link)
      .setURL(`https://github.com/${latest?.repo || 'zomop/as'}`)
  );
}

async function ensureMessage() {
  if (!channel) return;

  const envMsgId = String(process.env.STAFF_LOG_MESSAGE_ID || '').trim();
  if (envMsgId) {
    const msg = await channel.messages.fetch(envMsgId).catch(() => null);
    if (msg) {
      message = msg;
      return;
    }
  }

  const state = loadState();
  if (state.channelId === channel.id && state.messageId) {
    const msg = await channel.messages.fetch(state.messageId).catch(() => null);
    if (msg) {
      message = msg;
      return;
    }
  }

  message = await channel
    .send({
      content: YOUTUBE_URL, // URL di content -> Discord menampilkan video player
      embeds: [buildEmbed()],
      components: [buildRow()],
    })
    .catch((error) => {
      console.warn('[auto-pr-staff-log] gagal kirim pesan:', error.message);
      return null;
    });

  if (message) {
    saveState();
    console.log(
      `[auto-pr-staff-log] pesan baru: ${message.id} — ` +
        `set STAFF_LOG_MESSAGE_ID=${message.id} supaya tetap 1 pesan setelah restart`
    );
  }
}

async function flush() {
  editTimer = null;
  if (!message || !channel) return;
  try {
    await message.edit({
      content: YOUTUBE_URL,
      embeds: [buildEmbed()],
      components: [buildRow()],
    });
    lastEdit = Date.now();
  } catch {
    // pesan mungkin terhapus -> buat ulang
    message = null;
    await ensureMessage();
  }
}

function scheduleEdit() {
  const now = Date.now();
  if (now - lastEdit >= EDIT_COOLDOWN_MS) {
    flush();
  } else if (!editTimer) {
    editTimer = setTimeout(flush, EDIT_COOLDOWN_MS - (now - lastEdit));
  }
}

async function onProgress(event) {
  const d = latest || { merged: 0, failed: 0, started: Date.now() };

  switch (event.type) {
    case 'start':
      d.started = Date.now();
      d.repo = event.repo;
      d.maxPerHour = event.maxPerHour;
      d.status = `🟢 **Jalan** — maksimal ${event.ratePercent}% kuota · ${event.maxPerHour || '∞'} PR/jam`;
      d.color = 0x57f287;
      break;
    case 'iteration':
      d.status = `🔄 Iterasi #${event.iteration} — menyiapkan PR...`;
      d.color = 0x5865f2;
      break;
    case 'pr':
      d.prNumber = event.prNumber;
      d.prUrl = event.prUrl;
      d.status = `📝 PR #${event.prNumber} dibuat — menunggu merge...`;
      d.color = 0xfee75c;
      break;
    case 'merged':
      d.merged = event.merged;
      d.failed = event.failed;
      d.prNumber = event.prNumber;
      d.prUrl = event.prUrl;
      d.status = `✅ PR #${event.prNumber} merged — lanjut...`;
      d.color = 0x57f287;
      break;
    case 'failed':
      d.failed = event.failed;
      d.status = `❌ Iterasi #${event.iteration} gagal: ${String(event.error).slice(0, 150)}`;
      d.color = 0xed4245;
      break;
    case 'rate':
      d.quota = `${event.remaining}/${event.limit} (${event.percent}%)`;
      d.status = `⏳ Kuota ${event.percent}% — tunggu ${event.waitSec}s`;
      d.color = 0xfee75c;
      break;
    case 'sleep':
      d.status = `⏳ Batas ${event.maxPerHour} PR/jam — tunggu ${event.seconds}s`;
      d.color = 0xfee75c;
      break;
    case 'stop':
      d.status = `🛑 Berhenti — ${event.merged} merged, ${event.failed} gagal`;
      d.color = 0xed4245;
      break;
    default:
      break;
  }

  latest = d;

  if (!clientRef) return;
  if (!channel) channel = await findChannel(clientRef);
  if (!channel) return;
  if (!message) await ensureMessage();
  scheduleEdit();
}

async function startAutoPrStaffLog(client) {
  clientRef = client;
  channel = await findChannel(client);

  if (!channel) {
    console.warn(
      '[auto-pr-staff-log] channel staff log tidak ditemukan. ' +
        'Set STAFF_LOG_CHANNEL_ID atau buat channel bernama staff-log.'
    );
  } else {
    console.log(`[auto-pr-staff-log] channel: #${channel.name} (${channel.id})`);
    await ensureMessage();
  }

  return onProgress;
}

module.exports = { startAutoPrStaffLog, onProgress };
