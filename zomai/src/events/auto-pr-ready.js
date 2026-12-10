'use strict';

/**
 * auto-pr-ready.js — saat bot online, tampilkan status auto-PR di staff log.
 *
 * Arsitektur final (bot Zomai = Vercel serverless + gateway di GitHub Actions):
 *
 *   GitHub Actions (repo zomop/as, tiap 30 menit)
 *        └─ auto-pr-runner.js → bikin + merge PR di zomop/as
 *              └─ POST https://<bot>/api/auto-pr-status  (tiap progress)
 *                    └─ EDIT 1 pesan staff log + video player YouTube
 *
 *   Bot gateway (file ini) → cuma memastikan pesan itu SUDAH ADA sejak bot
 *   online, jadi channel nggak kosong menunggu run pertama.
 *
 * Kenapa loop-nya nggak di dalam bot? Karena token bawaan GitHub Actions di
 * repo bot cuma bisa nulis ke repo bot sendiri, sedangkan `zomop/as` itu repo
 * private terpisah. Loop-nya jadi harus jalan di Actions `zomop/as` (token
 * bawaannya otomatis punya akses tulis ke repo itu).
 *
 * Aktif hanya kalau AUTO_PR_ENABLED=true.
 */

const { Events } = require('discord.js');

module.exports = {
  name: Events.ClientReady,
  once: true,
  execute(client) {
    if (String(process.env.AUTO_PR_ENABLED || '').toLowerCase() !== 'true') return;

    (async () => {
      try {
        const { upsertAutoPrStatus } = require('../utils/auto-pr-staff-log');
        const result = await upsertAutoPrStatus({
          status:
            '🤖 **Bot online** — auto-PR jalan otomatis tiap 30 menit lewat ' +
            'GitHub Actions (`zomop/as`). Pesan ini di-edit tiap ada progress.',
          color: 0x5865f2,
          repo: process.env.AUTO_PR_REPO || 'zomop/as',
          merged: 0,
          failed: 0,
          maxPerHour: Number(process.env.AUTO_PR_MAX_PER_HOUR || 30),
          startedAt: Date.now(),
          event: 'boot',
        });
        console.log(`[auto-pr] staff log siap: ${result.action} ${result.messageId}`);
      } catch (error) {
        console.warn('[auto-pr] gagal kirim status boot:', error.message);
      }
    })();
  },
};
