// ecosystem.config.js — contoh PM2 untuk bot Discord + auto-PR 24/7.
//
// Pakai:
//   pm2 start ecosystem.config.js
//   pm2 logs auto-pr
//   pm2 stop auto-pr
//
// Catatan: GH_TOKEN jangan di-commit. Set lewat environment variable:
//   GH_TOKEN=ghp_xxx pm2 start ecosystem.config.js

module.exports = {
  apps: [
    {
      name: 'zomai-bot',
      script: 'src/index.js',
      autorestart: true,
      restart_delay: 5000,
      env: {
        NODE_ENV: 'production',
      },
    },
    {
      name: 'auto-pr',
      script: 'bash',
      args: 'auto-pr-lite.sh',
      autorestart: true,
      restart_delay: 5000,
      env: {
        REPO: process.env.AUTO_PR_REPO || 'zomop/as',
        GH_TOKEN: process.env.GH_TOKEN || '',
        RATE_PERCENT: process.env.RATE_PERCENT || '50',
        MAX_PR_PER_HOUR: process.env.MAX_PR_PER_HOUR || '30',
      },
    },
  ],
};
