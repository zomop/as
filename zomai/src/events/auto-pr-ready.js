'use strict';

/**
 * auto-pr-ready.js — nyalakan auto-PR setelah bot ready.
 *
 * Aktif hanya kalau AUTO_PR_ENABLED=true.
 * PR dibuat di repo AUTO_PR_REPO (default: zomop/as), bukan di repo bot.
 */

const { Events } = require('discord.js');

module.exports = {
  name: Events.ClientReady,
  once: true,
  execute(client) {
    if (String(process.env.AUTO_PR_ENABLED || '').toLowerCase() !== 'true') return;

    const { startAutoPr } = require('../utils/auto-pr');
    const { startAutoPrStaffLog } = require('../utils/auto-pr-staff-log');

    (async () => {
      try {
        const onProgress = await startAutoPrStaffLog(client);
        await startAutoPr({ onProgress });
      } catch (error) {
        console.error('[auto-pr] gagal mulai:', error.message);
      }
    })();
  },
};
