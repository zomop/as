#!/usr/bin/env node
/*
 * puh_checker.cjs - browser sidecar for puh-username-finder.
 *
 * The Rust program starts this script with Node.js and talks to it over
 * stdin/stdout, one JSON object per line:
 *
 *   {"id":1,"cmd":"open","url":"https://puh.gg/signup","headless":false}
 *   {"id":2,"cmd":"check","username":"vex","settleMs":2500}
 *   {"id":3,"cmd":"close"}
 *   {"id":4,"cmd":"quit"}
 *
 * Every command gets exactly one reply line carrying the same id:
 *
 *   {"id":1,"ok":true, ...}
 *   {"id":1,"ok":false,"kind":"blocked","error":"..."}
 *
 * What this script does: open the signup page, find the username field, type
 * one candidate at a time and report the validation feedback that is visible
 * on the page. What it never does: submit the form, create an account, fill
 * any other field, or try to get past a challenge, a CAPTCHA or a block.
 *
 * The page decides availability; this script only reports what it says.
 */
'use strict';

const readline = require('node:readline');

/** Selectors that identify the username field, most specific first. */
const USERNAME_SELECTORS = [
  'input[name="username"]',
  'input[id="username"]',
  'input[autocomplete="username"]',
  'input[name*="username" i]',
  'input[id*="username" i]',
  'input[placeholder*="username" i]',
  'input[aria-label*="username" i]',
  'input[data-testid*="username" i]',
  'input[name="handle"]',
  'input[id*="handle" i]',
  'input[name*="handle" i]',
  'input[placeholder*="handle" i]',
  'input[aria-label*="handle" i]',
  'input[name="nickname"]',
  'input[placeholder*="nickname" i]',
];

/** Any field a username could plausibly be typed into. */
const TEXT_INPUT_SELECTOR = [
  'input:not([type])',
  'input[type="text" i]',
  'input[type="search" i]',
  'input[type="tel" i]',
  'input[type="url" i]',
  'textarea',
].join(', ');

/** Page-wide elements that usually carry status or error text. */
const STATUS_SELECTOR = [
  '[role="alert"]',
  '[role="status"]',
  '[aria-live]',
  '[data-testid*="status" i]',
  '[data-testid*="feedback" i]',
  '[data-testid*="message" i]',
  '[data-testid*="error" i]',
  '[data-testid*="valid" i]',
  '[data-testid*="avail" i]',
  '[class*="error" i]',
  '[class*="success" i]',
  '[class*="available" i]',
  '[class*="taken" i]',
  '[class*="invalid" i]',
  '[class*="feedback" i]',
  '[class*="status" i]',
  '[class*="message" i]',
  '[class*="notice" i]',
  '[class*="toast" i]',
].join(', ');

/** Widgets that need a human to solve them. */
const CHALLENGE_SELECTOR = [
  'iframe[src*="challenges.cloudflare.com"]',
  'iframe[src*="recaptcha"]',
  'iframe[src*="hcaptcha"]',
  '.cf-turnstile',
  '#cf-challenge-running',
  '.g-recaptcha',
  '.h-captcha',
].join(', ');

/** Wording that means the site is challenging or limiting us. */
const BLOCK_PHRASES = [
  'just a moment',
  'checking your browser',
  'verify you are human',
  'verifying you are human',
  'are you a robot',
  'are you a human',
  'complete the security check',
  'security check to access',
  'attention required',
  'access denied',
  'too many requests',
  'rate limit',
  'slow down',
  'unusual traffic',
  'request blocked',
  'temporarily blocked',
  'enable javascript and cookies to continue',
  'please stand by',
];

/** Wording that suggests a success message is on screen. */
const POSITIVE_HINT = /available|is free|not taken|you can claim|can be claimed|is yours|good to go|looks good|congrat|✓|✔/i;

const LABEL_POSITIVE = /user\s*name|handle|claim|nick|alias|login/i;
const LABEL_NEGATIVE = /e-?mail|\bpassword\b|passcode|\bcode\b|\botp\b|invite|referral|coupon|promo|\bphone\b|\btel\b|mobile|\bzip\b|postal|address|street|\bcity\b|\bstate\b|\bcountry\b|company|organi[sz]ation|first\s*name|last\s*name|full\s*name|\bgiven\b|\bfamily\b|surname|\bage\b|birth|\bdob\b|\bsearch\b|\bquery\b|comment|subject|website|\btoken\b|secret|\bpin\b/i;

let playwright = null;
let browser = null;
let context = null;
let page = null;
let field = null;
/** Text of every element the page shows while the field is empty (hints, labels). */
let baseline = new Map();
let inflight = 0;
let lastActivity = 0;
let requestCount = 0;
let blockStatus = 0;
let shuttingDown = false;

class SidecarError extends Error {
  constructor(kind, message, extra) {
    super(message);
    this.name = 'SidecarError';
    this.kind = kind;
    this.extra = extra || {};
  }
}

function firstLine(message) {
  return String((message && message.message) || message || '').split('\n')[0].trim();
}

function clamp(value, low, high) {
  return Math.min(high, Math.max(low, value));
}

function norm(text) {
  return String(text || '').replace(/\s+/g, ' ').trim();
}

function reply(payload) {
  process.stdout.write(`${JSON.stringify(payload)}\n`);
}

let playwrightName = null;

function loadPlaywright() {
  if (playwright) {
    return playwright;
  }
  const problems = [];
  for (const name of ['playwright', 'playwright-core']) {
    try {
      playwright = require(name);
      playwrightName = name;
      return playwright;
    } catch (err) {
      problems.push(`${name}: ${firstLine(err)}`);
    }
  }
  throw new SidecarError(
    'unavailable',
    `Playwright is not installed (${problems.join('; ')}). Run "npm install" in the repository, or setup.bat on Windows`,
  );
}

/* ------------------------------------------------------------------ */
/* In-page helpers (serialised and run inside the page)                 */
/* ------------------------------------------------------------------ */

function collectInPage({ input, statusSelector, challengeSelector }) {
  const isVisible = (el) => {
    if (!el || typeof el.getBoundingClientRect !== 'function') {
      return false;
    }
    const rect = el.getBoundingClientRect();
    if (rect.width <= 1 || rect.height <= 1) {
      return false;
    }
    const style = window.getComputedStyle(el);
    return style.visibility !== 'hidden' && style.display !== 'none' && Number(style.opacity) > 0.05;
  };
  const textOf = (el) => (el.innerText || el.textContent || '').replace(/\s+/g, ' ').trim();

  // The block of the page that belongs to the username field.
  let scope = input.closest('form');
  if (!scope) {
    scope = input.parentElement;
    for (let depth = 0; depth < 6 && scope; depth += 1) {
      if (scope.querySelector('button, input[type="submit"], [role="button"]')) {
        break;
      }
      scope = scope.parentElement;
    }
  }
  scope = scope || input.parentElement || document.body;

  const described = new Set();
  for (const attr of ['aria-describedby', 'aria-errormessage']) {
    for (const id of (input.getAttribute(attr) || '').split(/\s+/)) {
      if (id) {
        described.add(id);
      }
    }
  }
  const ariaInvalid = input.getAttribute('aria-invalid');
  const skipped = new Set(['INPUT', 'TEXTAREA', 'SELECT', 'BUTTON', 'A', 'LABEL', 'SVG', 'PATH', 'IFRAME', 'SCRIPT', 'STYLE', 'NOSCRIPT', 'OPTION', 'IMG', 'VIDEO', 'AUDIO', 'CANVAS']);

  // A stable identity for an element, so that "the same element now shows
  // different text" can be told apart from "the text was always there".
  const keyOf = (el) => {
    if (el.id) {
      return `#${el.id}`;
    }
    const parts = [];
    let node = el;
    while (node && node !== document.body && parts.length < 8) {
      const parent = node.parentElement;
      const index = parent ? Array.prototype.indexOf.call(parent.children, node) : 0;
      parts.unshift(`${node.tagName.toLowerCase()}:${index}`);
      node = parent;
    }
    return parts.join('>');
  };

  const seen = new Set();
  const messages = [];
  const push = (el, near) => {
    if (!el || el === input || el.contains(input)) {
      return;
    }
    if (skipped.has(el.tagName)) {
      return;
    }
    if (el.closest('button, a, label, [role="button"]')) {
      return;
    }
    if (el.querySelector('input, textarea, select, button')) {
      return;
    }
    if (!isVisible(el)) {
      return;
    }
    const text = textOf(el);
    if (!text || text.length > 240) {
      return;
    }
    for (const child of el.children) {
      if (isVisible(child) && textOf(child) === text) {
        return; // the child carries the same text; keep the innermost element
      }
    }
    const key = keyOf(el);
    if (seen.has(key)) {
      return;
    }
    seen.add(key);
    const role = el.getAttribute('role') || '';
    const ariaLive = el.getAttribute('aria-live');
    const cls = (typeof el.className === 'string' ? el.className : (el.className && el.className.baseVal) || '').toLowerCase();
    const testid = (el.getAttribute('data-testid') || '').toLowerCase();
    const describedByField = described.has(el.id);
    messages.push({
      key,
      text,
      role,
      live: role === 'alert' || role === 'status' || (ariaLive !== null && ariaLive !== 'off'),
      near: near || describedByField,
      error:
        /error|invalid|destructive|danger/.test(cls) ||
        /error|invalid/.test(testid) ||
        role === 'alert' ||
        (describedByField && ariaInvalid === 'true'),
      fresh: false,
    });
  };

  for (const el of scope.querySelectorAll('*')) {
    push(el, true);
  }
  for (const el of document.querySelectorAll(statusSelector)) {
    push(el, scope.contains(el));
  }
  for (const id of described) {
    push(document.getElementById(id), true);
  }

  const buttons = Array.from(scope.querySelectorAll('button, input[type="submit"], [role="button"]')).filter(
    (el) => isVisible(el) && !el.contains(input),
  );
  const buttonLabel = (el) => textOf(el) || el.getAttribute('value') || el.getAttribute('aria-label') || '';
  const submit =
    buttons.find((el) => /claim|continue|next|sign\s*up|create|submit|save|join|register|start/i.test(buttonLabel(el))) ||
    buttons[buttons.length - 1] ||
    null;

  const bodyText = (document.body && document.body.innerText) || '';
  const stepMatch = bodyText.match(/step\s*\d+\s*(?:of|\/)\s*\d+/i);
  const challenges = Array.from(document.querySelectorAll(challengeSelector)).filter(isVisible);

  return {
    messages,
    value: input.value || '',
    ariaInvalid: ariaInvalid === 'true' ? true : ariaInvalid === 'false' ? false : null,
    submitDisabled: submit
      ? submit.disabled === true || submit.getAttribute('aria-disabled') === 'true' || submit.hasAttribute('data-disabled')
      : null,
    submitText: submit ? buttonLabel(submit).slice(0, 60) : null,
    step: stepMatch ? stepMatch[0].replace(/\s+/g, ' ') : null,
    url: window.location.href,
    title: document.title || '',
    challenges: challenges.filter((el) => scope.contains(el) || (input.parentElement && input.parentElement.contains(el))).length,
  };
}

function pageTextInPage() {
  return ((document.body && document.body.innerText) || '').replace(/\s+/g, ' ').trim().slice(0, 600);
}

function clickInPage(sources) {
  const isVisible = (el) => {
    const rect = el.getBoundingClientRect();
    if (rect.width <= 1 || rect.height <= 1) {
      return false;
    }
    const style = window.getComputedStyle(el);
    return style.visibility !== 'hidden' && style.display !== 'none' && Number(style.opacity) > 0.05;
  };
  const label = (el) => (el.innerText || el.value || el.textContent || '').replace(/\s+/g, ' ').trim();
  const candidates = Array.from(document.querySelectorAll('button, a, [role="button"], input[type="submit"], input[type="button"]')).filter(isVisible);
  for (const source of sources) {
    const pattern = new RegExp(source, 'i');
    const hit = candidates.find((el) => pattern.test(label(el)));
    if (hit) {
      const text = label(hit);
      hit.click();
      return text;
    }
  }
  return null;
}

/* ------------------------------------------------------------------ */
/* Page helpers                                                        */
/* ------------------------------------------------------------------ */

function trackRequests(target) {
  inflight = 0;
  requestCount = 0;
  blockStatus = 0;
  lastActivity = Date.now();
  const counted = (type) => type === 'xhr' || type === 'fetch' || type === 'document';
  target.on('request', (request) => {
    if (counted(request.resourceType())) {
      inflight += 1;
      requestCount += 1;
      lastActivity = Date.now();
    }
  });
  const finished = (request) => {
    if (counted(request.resourceType())) {
      inflight = Math.max(0, inflight - 1);
      lastActivity = Date.now();
    }
  };
  target.on('requestfinished', finished);
  target.on('requestfailed', finished);
  target.on('response', (response) => {
    const status = response.status();
    const type = response.request().resourceType();
    if ((status === 403 || status === 429 || status === 503) && counted(type)) {
      blockStatus = status;
    }
  });
}

async function visibleText(target) {
  return target.evaluate(pageTextInPage).catch(() => '');
}

async function detectBlock(target, status) {
  if (status === 403 || status === 429 || status === 503) {
    const text = (await visibleText(target)).toLowerCase();
    if (status === 429 || BLOCK_PHRASES.some((phrase) => text.includes(phrase))) {
      return `the server answered with HTTP ${status}`;
    }
  }
  const info = await target
    .evaluate(() => {
      const text = ((document.body && document.body.innerText) || '').slice(0, 6000).toLowerCase();
      return { title: (document.title || '').toLowerCase(), text };
    })
    .catch(() => null);
  if (!info) {
    return null;
  }
  const haystack = `${info.title}\n${info.text}`;
  const phrase = BLOCK_PHRASES.find((candidate) => haystack.includes(candidate));
  if (phrase) {
    return `the page shows "${phrase}"`;
  }
  return null;
}

async function dismissCookieBanner(target) {
  const patterns = [
    /^(reject( all)?|decline( all)?|only necessary|necessary only|essential only|use necessary cookies only)$/i,
    /^(accept( all)?( cookies)?|agree( to all)?|allow all|got it|ok|okay|understood|i agree|dismiss|close)$/i,
  ];
  const clicked = await target
    .evaluate((list) => {
      const isVisible = (el) => {
        const rect = el.getBoundingClientRect();
        if (rect.width <= 1 || rect.height <= 1) {
          return false;
        }
        const style = window.getComputedStyle(el);
        return style.visibility !== 'hidden' && style.display !== 'none' && Number(style.opacity) > 0.05;
      };
      const label = (el) => (el.innerText || el.textContent || '').replace(/\s+/g, ' ').trim();
      const containers = Array.from(
        document.querySelectorAll('[id*="cookie" i], [class*="cookie" i], [id*="consent" i], [class*="consent" i], [id*="gdpr" i], [class*="gdpr" i], [role="dialog"]'),
      ).filter(isVisible);
      const buttons = [];
      for (const container of containers) {
        for (const button of container.querySelectorAll('button, [role="button"], a')) {
          if (isVisible(button)) {
            buttons.push(button);
          }
        }
      }
      const regexes = list.map((source) => new RegExp(source, 'i'));
      for (const regex of regexes) {
        const hit = buttons.find((button) => regex.test(label(button)));
        if (hit) {
          const text = label(hit);
          hit.click();
          return text;
        }
      }
      return null;
    }, patterns.map((pattern) => pattern.source))
    .catch(() => null);
  if (clicked) {
    await target.waitForTimeout(500);
  }
  return clicked;
}

async function clickIntro(target) {
  const patterns = [/^claim\b/i, /^(get started|start|begin|continue|next|let'?s go)\b/i];
  const clicked = await target.evaluate(clickInPage, patterns.map((pattern) => pattern.source)).catch(() => null);
  if (clicked) {
    await target.waitForLoadState('domcontentloaded', { timeout: 10000 }).catch(() => {});
    await target.waitForTimeout(1200);
  }
  return clicked;
}

async function usable(locator) {
  try {
    return (await locator.isVisible()) && (await locator.isEditable());
  } catch (err) {
    return false;
  }
}

function scoreLabel(label) {
  const text = String(label || '').toLowerCase();
  if (LABEL_NEGATIVE.test(text)) {
    return -1;
  }
  if (LABEL_POSITIVE.test(text)) {
    return 3;
  }
  if (/\bname\b/.test(text)) {
    return 1;
  }
  return 0;
}

async function findUsernameField(target) {
  for (const selector of USERNAME_SELECTORS) {
    const locator = target.locator(selector);
    const count = Math.min(await locator.count().catch(() => 0), 5);
    for (let index = 0; index < count; index += 1) {
      const candidate = locator.nth(index);
      if (await usable(candidate)) {
        return { locator: candidate, description: selector };
      }
    }
  }

  // Fall back to the most plausible visible text input.
  const locator = target.locator(TEXT_INPUT_SELECTOR);
  const count = Math.min(await locator.count().catch(() => 0), 12);
  let best = null;
  let usableCount = 0;
  for (let index = 0; index < count; index += 1) {
    const candidate = locator.nth(index);
    if (!(await usable(candidate))) {
      continue;
    }
    usableCount += 1;
    const label = await candidate
      .evaluate((el) => {
        const labels = Array.from(el.labels || []).map((item) => item.innerText || item.textContent || '');
        return [
          el.getAttribute('aria-label'),
          el.getAttribute('placeholder'),
          ...labels,
          el.getAttribute('name'),
          el.id,
          el.getAttribute('data-testid'),
          el.getAttribute('autocomplete'),
        ]
          .filter(Boolean)
          .join(' ');
      })
      .catch(() => '');
    const score = scoreLabel(label);
    if (score < 0) {
      continue;
    }
    if (!best || score > best.score) {
      best = { locator: candidate, score, label: norm(label) };
    }
  }
  if (best && (best.score > 0 || usableCount === 1)) {
    return {
      locator: best.locator,
      description: `${TEXT_INPUT_SELECTOR}${best.label ? ` (label: "${best.label.slice(0, 60)}")` : ''}`,
    };
  }
  return null;
}

async function prepare(target, prepareMs) {
  const deadline = Date.now() + prepareMs;
  let clicks = 0;
  let attempts = 0;
  while (Date.now() < deadline && attempts < 40) {
    attempts += 1;
    const found = await findUsernameField(target);
    if (found) {
      return found;
    }
    if (clicks < 2 && (await clickIntro(target))) {
      clicks += 1;
      await dismissCookieBanner(target);
      const blocked = await detectBlock(target, 0);
      if (blocked) {
        throw new SidecarError('blocked', blocked, { visibleText: await visibleText(target) });
      }
      continue;
    }
    await target.waitForTimeout(600);
  }
  return null;
}

async function collect(target, current) {
  const handle = await current.locator.elementHandle({ timeout: 5000 }).catch(() => null);
  if (!handle) {
    throw new SidecarError('lost_field', 'the username field is no longer on the page');
  }
  try {
    return await target.evaluate(collectInPage, {
      input: handle,
      statusSelector: STATUS_SELECTOR,
      challengeSelector: CHALLENGE_SELECTOR,
    });
  } finally {
    await handle.dispose().catch(() => {});
  }
}

async function fillField(target, current, value) {
  try {
    await current.locator.fill(value, { timeout: 8000 });
    return;
  } catch (err) {
    // Something may be covering the field (a cookie banner or a dialog).
    await dismissCookieBanner(target);
    try {
      await current.locator.fill(value, { timeout: 8000 });
      return;
    } catch (retryErr) {
      const message = firstLine(retryErr);
      if (/not visible|detached|hidden|not attached/i.test(message)) {
        throw new SidecarError('lost_field', `the username field disappeared: ${message}`);
      }
      if (/intercepts pointer events|not enabled|not editable|timeout|waiting for/i.test(message)) {
        throw new SidecarError('field_blocked', `the username field cannot be filled: ${message}`);
      }
      throw new SidecarError('other', `could not fill the username field: ${message}`);
    }
  }
}

/** Waits until the page has stopped reacting to the last input. */
async function settleAfterInput(target, current, maxMs, minMs = 600) {
  const start = Date.now();
  let previous = null;
  let stable = 0;
  while (Date.now() - start < maxMs) {
    await target.waitForTimeout(150);
    const snapshot = await collect(target, current).catch(() => null);
    if (!snapshot) {
      continue;
    }
    const signature = snapshot.messages.map((message) => norm(message.text)).join('\u0001');
    const idle = inflight === 0 && Date.now() - lastActivity > 350;
    if (signature === previous && idle) {
      stable += 1;
      if (stable >= 2 && Date.now() - start >= minMs) {
        return;
      }
    } else {
      stable = 0;
    }
    previous = signature;
  }
}

/* ------------------------------------------------------------------ */
/* Commands                                                            */
/* ------------------------------------------------------------------ */

async function ensureBrowser(command) {
  if (browser) {
    return;
  }
  loadPlaywright();
  const options = {
    headless: Boolean(command.headless),
    args: Array.isArray(command.args) ? command.args.map(String) : [],
  };
  if (command.executablePath) {
    options.executablePath = String(command.executablePath);
  } else if (command.channel && command.channel !== 'chromium') {
    options.channel = String(command.channel);
  }
  try {
    browser = await playwright.chromium.launch(options);
  } catch (err) {
    throw new SidecarError(
      'unavailable',
      `could not start the browser: ${firstLine(err)}. Run "npx playwright install chromium" (setup.bat does this) or pick an installed browser with --channel chrome or --channel msedge`,
    );
  }
}

/** Maps each visible text element to the text it shows. */
function textByElement(messages) {
  return new Map(messages.map((message) => [message.key, norm(message.text)]));
}

/** `true` when the element already showed this text with an empty field. */
function isStatic(message) {
  return baseline.get(message.key) === norm(message.text);
}

async function closeContext() {
  if (context) {
    await context.close().catch(() => {});
  }
  context = null;
  page = null;
  field = null;
  baseline = new Map();
}

async function closeBrowser() {
  await closeContext();
  if (browser) {
    await browser.close().catch(() => {});
  }
  browser = null;
}

async function open(command) {
  const url = String(command.url || '');
  if (!/^(https?|file):/i.test(url)) {
    throw new SidecarError('navigation', `refusing to open "${url}": only http(s) and file URLs are allowed`);
  }
  const timeout = clamp(Number(command.timeoutMs) || 30000, 5000, 180000);
  const prepareMs = clamp(Number(command.prepareMs) || 20000, 2000, 60000);
  await ensureBrowser(command);
  await closeContext();
  context = await browser.newContext({
    locale: String(command.locale || 'en-US'),
    viewport: { width: 1280, height: 900 },
  });
  page = await context.newPage();
  trackRequests(page);

  let response;
  try {
    response = await page.goto(url, { waitUntil: 'domcontentloaded', timeout });
  } catch (err) {
    throw new SidecarError('navigation', `could not load ${url}: ${firstLine(err)}`);
  }
  const status = response ? response.status() : 0;
  await page.waitForTimeout(750);

  const blocked = await detectBlock(page, status);
  if (blocked) {
    throw new SidecarError('blocked', blocked, { visibleText: await visibleText(page) });
  }
  await dismissCookieBanner(page);

  field = await prepare(page, prepareMs);
  if (!field) {
    throw new SidecarError('not_found', 'could not find a username field on the page', {
      visibleText: await visibleText(page),
    });
  }

  // Remember what the page shows while the field is empty: hints and labels
  // are not feedback about a candidate.
  await fillField(page, field, '');
  await settleAfterInput(page, field, 1500);
  const snapshot = await collect(page, field);
  baseline = textByElement(snapshot.messages);
  if (snapshot.challenges > 0) {
    throw new SidecarError('blocked', 'the form contains a challenge that needs a person', {
      visibleText: await visibleText(page),
    });
  }

  return {
    url: page.url(),
    title: await page.title(),
    field: field.description,
    step: snapshot.step,
    browser: browser.version(),
    status,
  };
}

async function check(command) {
  const username = String(command.username || '');
  if (!page || !field) {
    throw new SidecarError('other', 'the page is not open; send "open" first');
  }
  const settleMs = clamp(Number(command.settleMs) || 2500, 300, 20000);

  const blockedBefore = await detectBlock(page, 0);
  if (blockedBefore) {
    throw new SidecarError('blocked', blockedBefore, { visibleText: await visibleText(page) });
  }

  let reference = textByElement((await collect(page, field)).messages);

  // A success message must never be read as the answer for the next
  // candidate: clear the field first and let the page drop the message.
  const showsSuccess = (await collect(page, field)).messages.some(
    (message) => !isStatic(message) && POSITIVE_HINT.test(message.text),
  );
  if (showsSuccess) {
    await fillField(page, field, '');
    await settleAfterInput(page, field, Math.min(settleMs, 1500));
    reference = textByElement((await collect(page, field)).messages);
  }

  const requestsBefore = requestCount;
  blockStatus = 0;
  await fillField(page, field, username);
  await settleAfterInput(page, field, settleMs);
  await field.locator.evaluate((el) => el.blur()).catch(() => {});
  await settleAfterInput(page, field, Math.min(settleMs, 1200), 300);

  if (blockStatus) {
    throw new SidecarError('blocked', `the site answered with HTTP ${blockStatus} while checking a username`, {
      visibleText: await visibleText(page),
    });
  }
  const blockedAfter = await detectBlock(page, 0);
  if (blockedAfter) {
    throw new SidecarError('blocked', blockedAfter, { visibleText: await visibleText(page) });
  }
  if (!(await field.locator.isVisible().catch(() => false))) {
    throw new SidecarError('lost_field', 'the username field is no longer visible after filling it');
  }

  const snapshot = await collect(page, field);
  if (snapshot.challenges > 0) {
    throw new SidecarError('blocked', 'the form contains a challenge that needs a person', {
      visibleText: await visibleText(page),
    });
  }
  const requestSeen = requestCount > requestsBefore;
  const needle = username.toLowerCase();
  const messages = snapshot.messages
    .filter((message) => !isStatic(message))
    .map((message) => {
      const text = norm(message.text);
      return Object.assign({}, message, {
        text,
        fresh: requestSeen || reference.get(message.key) !== text || text.toLowerCase().includes(needle),
      });
    });

  return {
    username,
    evidence: {
      value: snapshot.value,
      messages,
      ariaInvalid: snapshot.ariaInvalid,
      submitDisabled: snapshot.submitDisabled,
      submitText: snapshot.submitText,
      step: snapshot.step,
      url: snapshot.url,
      title: snapshot.title,
      requestSeen,
    },
  };
}

async function dispatch(command) {
  switch (command && command.cmd) {
    case 'ping':
      return { node: process.version };
    case 'open':
      return open(command);
    case 'check':
      return check(command);
    case 'close':
      await closeBrowser();
      return {};
    case 'quit':
      await closeBrowser();
      return { quit: true };
    default:
      throw new SidecarError('protocol', `unknown command: ${String(command && command.cmd)}`);
  }
}

async function handleLine(text) {
  let command;
  try {
    command = JSON.parse(text);
  } catch (err) {
    reply({ id: null, ok: false, kind: 'protocol', error: `invalid JSON: ${err.message}` });
    return;
  }
  const id = command && command.id !== undefined ? command.id : null;
  try {
    const result = await dispatch(command);
    reply(Object.assign({ id, ok: true }, result));
    if (result && result.quit) {
      setImmediate(() => process.exit(0));
    }
  } catch (err) {
    const kind = err instanceof SidecarError ? err.kind : 'other';
    const message = err instanceof SidecarError ? err.message : `internal sidecar error: ${firstLine(err)}`;
    reply(Object.assign({ id, ok: false, kind, error: message }, err instanceof SidecarError ? err.extra : {}));
  }
}

async function shutdown(code) {
  if (shuttingDown) {
    return;
  }
  shuttingDown = true;
  try {
    await closeBrowser();
  } catch (err) {
    /* nothing useful to do while exiting */
  }
  process.exit(code);
}

function main() {
  try {
    loadPlaywright();
  } catch (err) {
    reply({ event: 'ready', ok: false, kind: err.kind || 'unavailable', error: err.message });
    process.exit(1);
  }
  let version = null;
  try {
    version = require(`${playwrightName}/package.json`).version;
  } catch (err) {
    version = null;
  }
  process.stdout.on('error', () => process.exit(1));
  reply({ event: 'ready', ok: true, playwright: version, node: process.version });

  const input = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
  let chain = Promise.resolve();
  input.on('line', (line) => {
    const text = line.trim();
    if (!text) {
      return;
    }
    chain = chain.then(() => handleLine(text)).catch((err) => {
      reply({ id: null, ok: false, kind: 'other', error: `internal sidecar error: ${firstLine(err)}` });
    });
  });
  input.on('close', () => shutdown(0));
  process.on('SIGINT', () => shutdown(130));
  process.on('SIGTERM', () => shutdown(143));
}

main();
