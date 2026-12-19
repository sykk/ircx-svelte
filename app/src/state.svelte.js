// UI state, built from the core's snapshot and events (crates/core/src/events.rs).

import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { fold, nickColor } from './lib/irc-format.js';
import { DEFAULT_APPEARANCE, parseTheme } from './lib/theme.js';

export const SERVER_BUFFER = '*server*';
const MAX_LINES = 3000;
const PAGE = 200;
/** Older messages to ask the server for at once, and how long to wait. */
const SERVER_PAGE = 100;
const SERVER_WAIT_MS = 15_000;

export const app = $state({
  /** id -> network */
  networks: {},
  /** { network, buffer } where buffer is a folded key */
  current: null,
  ready: false,
  error: null,
  /** The open settings section ('notifications', 'networks'), or null. */
  settings: null,
  /** On the Networks page: null for the list, or { network: id | null } for its form. */
  setup: null,
  /** How the window looks (the Appearance page; src/lib/theme.js). */
  appearance: { ...DEFAULT_APPEARANCE },
  /** Installed themes that loaded, and those that didn't (with `problems`). */
  themes: [],
  brokenThemes: [],
  /** Installed plugins (chat_plugins::PluginInfo), for Settings → Plugins
   *  and completing their /commands. */
  plugins: [],
  /** Notification levels that differ from the defaults: { network, buffer | null,
   *  level: 'all' | 'highlights' | 'mute' }. A conversation's rule wins over its network's. */
  notifyRules: [],
});

/** The level for a conversation, else its network's, else null (the defaults). */
export function notifyLevel(network, buffer) {
  const key = buffer == null ? null : fold(buffer);
  const find = (k) => app.notifyRules.find((r) => r.network === network && (r.buffer == null ? null : fold(r.buffer)) === k);
  return (key != null && find(key)?.level) || find(null)?.level || null;
}

/** The rule set on exactly this conversation (or network, for a null buffer). */
export function ownNotifyLevel(network, buffer) {
  const key = buffer == null ? null : fold(buffer);
  return app.notifyRules.find((r) => r.network === network && (r.buffer == null ? null : fold(r.buffer)) === key)?.level ?? null;
}

/** Sets a conversation's (or a whole network's) level; null goes back to the
 *  defaults. Returns the saved app settings. */
export async function setNotifyLevel(network, buffer, level) {
  const saved = await invoke('set_notify_level', { network, buffer, level });
  app.notifyRules = saved.notifyRules ?? [];
  return saved;
}

/** Reads the installed plugins again. */
export async function reloadPlugins() {
  try {
    app.plugins = await invoke('plugins');
  } catch (e) {
    console.error('could not read the plugins', e);
  }
}

/** Whether a plugin may act in this conversation (chat_plugins::Scope). */
export function pluginAllowed(p, network, buffer) {
  if (p.scope?.kind !== 'only') return true;
  return p.scope.places.some(
    (pl) => pl.network === network && (pl.buffer == null || (buffer !== SERVER_BUFFER && fold(pl.buffer) === fold(buffer))),
  );
}

/** The /commands of plugins that are on, and allowed in this conversation if given. */
export const pluginCommands = (network = null, buffer = null) =>
  app.plugins
    .filter((p) => p.status === 'on' && (network == null || pluginAllowed(p, network, buffer)))
    .flatMap((p) => p.manifest?.commands.map((c) => c.name) ?? []);

/** A nick's colour, or null when nick colours are off. */
export const nickTint = (nick) => (app.appearance.nickColors ? nickColor(nick) : null);

function setThemes(sources) {
  const parsed = sources.map(parseTheme);
  app.themes = parsed.filter((t) => !t.problems.length);
  app.brokenThemes = parsed.filter((t) => t.problems.length);
}

/** Reads the themes folder again (the folder is also watched, but this is
 *  at once). */
export async function reloadThemes() {
  setThemes(await invoke('themes'));
}

/** Changes and saves the appearance; on failure, puts the old one back and
 *  throws why. */
export async function setAppearance(change) {
  const before = $state.snapshot(app.appearance);
  Object.assign(app.appearance, change);
  try {
    app.appearance = await invoke('set_appearance', { appearance: $state.snapshot(app.appearance) });
  } catch (e) {
    app.appearance = before;
    throw e;
  }
}

/** Reads the appearance and the installed themes, and follows the themes
 *  folder. Failing here only means the default look. */
async function loadAppearance() {
  await listen('themes-changed', (e) => setThemes(e.payload));
  const [settings, themes] = await Promise.allSettled([invoke('app_settings'), invoke('themes')]);
  if (themes.status === 'fulfilled') setThemes(themes.value);
  else console.error('could not read the themes', themes.reason);
  if (settings.status === 'fulfilled' && settings.value.appearance) {
    app.appearance = { ...DEFAULT_APPEARANCE, ...settings.value.appearance };
  }
  if (settings.status === 'fulfilled') app.notifyRules = settings.value.notifyRules ?? [];
}

/** Opens settings, optionally at a network's form (`network: null` adds one),
 *  or with 'here' on the Notifications page, at the open conversation's level. */
export function openSettings(section = 'notifications', setup = null) {
  app.settings = section;
  app.setup = setup;
}

export function closeSettings() {
  app.settings = null;
  app.setup = null;
}

let nextUid = 1;

export const isChannel = (name) => /^[#&!+]/.test(name);

/** `AB:CD:…`, the way browsers show certificate fingerprints. */
export function prettyFingerprint(hex) {
  return (hex.match(/../g) ?? []).join(':').toUpperCase();
}

export function displayName(n) {
  return n.info.settings.name || n.serverName || n.info.settings.host;
}

function ensureNetwork(info) {
  let n = app.networks[info.id];
  if (!n) {
    n = app.networks[info.id] = {
      id: info.id,
      info,
      status: { state: 'disconnected', error: null },
      nick: null,
      serverName: null,
      buffers: {},
      /** Watched (MONITOR) nicks that are online. */
      online: [],
      /** { fingerprint, reason } when the server's certificate was rejected. */
      untrusted: null,
      /** The connection lets us reply to / react to messages. */
      replies: false,
      reactions: false,
      typing: false,
      redaction: false,
      /** { maxBytes, maxLines } when several lines can go as one message. */
      multiline: null,
      /** A soju account that can add and change networks right now. */
      bouncer: false,
      /** The server has you marked away (your /away, or auto-away). */
      away: false,
    };
    ensureBuffer(info.id, SERVER_BUFFER);
  } else {
    n.info = info;
  }
  return n;
}

export function ensureBuffer(networkId, name) {
  const n = app.networks[networkId];
  if (!n) return null;
  const key = fold(name);
  if (!n.buffers[key]) {
    n.buffers[key] = {
      name,
      key,
      lines: [],
      users: [],
      topic: '',
      joined: false,
      unread: 0,
      highlight: false,
      /** Read up to this time (ms), here or on another client. */
      readTime: null,
      /** The read marker when the buffer was opened: where "New messages" goes. */
      markerAt: null,
      historyLoaded: name === SERVER_BUFFER, // the server buffer isn't stored
      noMoreHistory: name === SERVER_BUFFER,
      loadingHistory: false,
      /** Everything stored locally is shown; older comes from the server. */
      localDone: name === SERVER_BUFFER,
      /** Who's typing here: nick -> 'active' | 'paused'. */
      typing: {},
    };
  }
  return n.buffers[key];
}

/** Buffers in sidebar order: server, channels, then private chats. */
export function sortedBuffers(n) {
  const all = Object.values(n.buffers);
  const by = (a, b) => a.key.localeCompare(b.key);
  return [
    ...all.filter((b) => b.name === SERVER_BUFFER),
    ...all.filter((b) => isChannel(b.name)).sort(by),
    ...all.filter((b) => b.name !== SERVER_BUFFER && !isChannel(b.name)).sort(by),
  ];
}

/** For a watched nick: true (online), false (offline), or null if not watched. */
export function presence(n, nick) {
  const key = fold(nick);
  if (!n.info.settings.monitor?.some((m) => fold(m) === key)) return null;
  return n.online.some((o) => fold(o) === key);
}

/** Networks in order, each bouncer account followed by its networks. */
export function networkList() {
  const account = (n) => n.info.settings.bouncer?.account ?? n.id;
  return Object.values(app.networks).sort(
    (a, b) => account(a) - account(b) || !!a.info.settings.bouncer - !!b.info.settings.bouncer || a.id - b.id,
  );
}

/** For a bouncer network: its account. */
export function bouncerAccount(n) {
  const link = n.info.settings.bouncer;
  return link ? app.networks[link.account] ?? null : null;
}

export function currentNetwork() {
  return app.current ? app.networks[app.current.network] ?? null : null;
}

export function currentBuffer() {
  const n = currentNetwork();
  return n ? n.buffers[app.current.buffer] ?? null : null;
}

export function select(networkId, name) {
  const b = ensureBuffer(networkId, name);
  if (!b) return;
  app.current = { network: networkId, buffer: b.key };
  b.markerAt = b.readTime;
  b.unread = 0;
  b.highlight = false;
  // Opening shows what's stored; joining already asked the server for news.
  if (!b.historyLoaded) loadHistory(networkId, b, { server: false }).then(() => markRead(networkId, b));
  else markRead(networkId, b);
}

const isChat = (l) => l.kind === 'message' || l.kind === 'action' || l.kind === 'notice';

/** Pending read markers to send, per buffer, so reading a busy channel
 *  doesn't send one per line. */
const markTimers = new Map();

/** Marks what's shown in a buffer as read (when the user is looking at it). */
export function markRead(networkId, b) {
  if (!windowFocused() || !isCurrent(networkId, b.name)) return;
  b.unread = 0;
  b.highlight = false;
  const last = b.lines.at(-1)?.time;
  if (b.name === SERVER_BUFFER || !last || last <= (b.readTime ?? 0)) return;
  b.readTime = last;
  const id = `${networkId}/${b.key}`;
  clearTimeout(markTimers.get(id));
  markTimers.set(
    id,
    setTimeout(() => {
      markTimers.delete(id);
      invoke('mark_read', { network: networkId, buffer: b.name, time: b.readTime }).catch((e) =>
        console.warn('mark_read failed', e),
      );
    }, 500),
  );
}

/** Moves to the next/previous buffer across all networks. */
export function selectRelative(step) {
  const all = networkList().flatMap((n) => sortedBuffers(n).map((b) => [n.id, b]));
  if (!all.length) return;
  const i = all.findIndex(([id, b]) => id === app.current?.network && b.key === app.current?.buffer);
  const [id, b] = all[(i + step + all.length) % all.length];
  select(id, b.name);
}

function toLine(l) {
  return { ...l, reactions: l.reactions ?? [], uid: nextUid++ };
}

/** Typing states expire if no update follows (the spec's timeouts). */
const TYPING_EXPIRY = { active: 6_000, paused: 30_000 };
const typingTimers = new Map();

function setTyping(networkId, b, nick, state) {
  const id = `${networkId}/${b.key}/${fold(nick)}`;
  clearTimeout(typingTimers.get(id));
  typingTimers.delete(id);
  const others = Object.fromEntries(Object.entries(b.typing).filter(([n]) => fold(n) !== fold(nick)));
  if (state === 'done' || !TYPING_EXPIRY[state]) {
    if (Object.keys(others).length !== Object.keys(b.typing).length) b.typing = others;
    return;
  }
  b.typing = { ...others, [nick]: state };
  typingTimers.set(
    id,
    setTimeout(() => {
      typingTimers.delete(id);
      setTyping(networkId, b, nick, 'done');
    }, TYPING_EXPIRY[state]),
  );
}

/** Adds or removes one person's emoji on a line, keeping first-seen order. */
function applyReaction(line, nick, emoji, remove) {
  const same = (r) => r.emoji === emoji && fold(r.nick) === fold(nick);
  if (remove) line.reactions = line.reactions.filter((r) => !same(r));
  else if (!line.reactions.some(same)) line.reactions = [...line.reactions, { nick, emoji }];
}

/** Requests for older server history in flight: "network/buffer key" ->
 *  { resolve, boundary: uid of the oldest line shown when it was sent }. */
const olderWaiting = new Map();
const olderKey = (networkId, name) => `${networkId}/${fold(name)}`;

/** Loads a page of older history into a buffer: from the local store, then,
 *  once that runs out, from the server (IRCv3 chathistory). Resolves with how
 *  many lines were added, once they're in. */
export async function loadHistory(networkId, b, { server = true } = {}) {
  if (b.loadingHistory || b.noMoreHistory) return 0;
  b.loadingHistory = true;
  try {
    if (!b.localDone) {
      // Older than the oldest one shown (live lines are stored too, so this
      // never duplicates).
      const before = b.lines.length ? b.lines[0].time : null;
      const rows = await invoke('backlog', { network: networkId, buffer: b.name, before, limit: PAGE });
      if (rows.length) b.lines.unshift(...rows.map(toLine));
      if (rows.length < PAGE) b.localDone = true;
      b.historyLoaded = true;
      if (rows.length || !server) return rows.length;
    }
    return server ? await fetchOlder(networkId, b) : 0;
  } catch (e) {
    localLine(networkId, b.name, `Couldn't load history: ${e}`);
    return 0;
  } finally {
    b.loadingHistory = false;
  }
}

/** Asks the server for messages older than the oldest shown. */
async function fetchOlder(networkId, b) {
  const n = app.networks[networkId];
  if (n?.status.state !== 'connected') return 0; // maybe once connected
  const anchor = b.lines.find((l) => l.msgid);
  const asked = await invoke('fetch_older', {
    network: networkId,
    buffer: b.name,
    msgid: anchor?.msgid ?? null,
    time: b.lines[0]?.time ?? null,
    limit: SERVER_PAGE,
  }).catch(() => null); // disconnected meanwhile: try again later
  if (asked === false) b.noMoreHistory = true; // the server keeps no history
  if (!asked) return 0;
  const shown = b.lines.length;
  const key = olderKey(networkId, b.name);
  const result = await new Promise((resolve) => {
    olderWaiting.set(key, { resolve, boundary: b.lines[0]?.uid ?? null });
    setTimeout(() => resolve({ more: true }), SERVER_WAIT_MS);
  });
  olderWaiting.delete(key);
  if (!result.more) b.noMoreHistory = true;
  return b.lines.length - shown;
}

/** Shows a client-side message (such as an input error) in a buffer. */
export function localLine(networkId, bufferName, text, kind = 'error') {
  const b = ensureBuffer(networkId, bufferName);
  if (b) pushLine(b, { kind, text, time: Date.now(), nick: null, own: false, highlight: false });
}

function pushLine(b, line) {
  // Chat history can arrive after newer lines (our own join, say): keep time order.
  let i = b.lines.length;
  while (i > 0 && b.lines[i - 1].time > line.time) i--;
  // Fetched older history goes before what was shown, even lines from the
  // same millisecond.
  const waiting = olderWaiting.get(olderKey(line.network, b.name));
  if (waiting && line.history && waiting.boundary != null) {
    const at = b.lines.findIndex((l) => l.uid === waiting.boundary);
    if (at >= 0 && i > at) i = at;
  }
  b.lines.splice(i, 0, toLine(line));
  // Trim the oldest, unless older lines are being added on purpose.
  if (b.lines.length > MAX_LINES && !waiting) {
    b.lines.splice(0, b.lines.length - MAX_LINES);
    b.noMoreHistory = false; // trimmed lines can be loaded again
    b.localDone = false;
  }
}

function isCurrent(networkId, name) {
  return app.current?.network === networkId && app.current?.buffer === fold(name);
}

function windowFocused() {
  return document.hasFocus() && document.visibilityState === 'visible';
}

export function applyEvent(ev) {
  switch (ev.type) {
    case 'networkUpdated':
      ensureNetwork(ev.network);
      if (!app.current) select(ev.network.id, SERVER_BUFFER);
      break;
    case 'networkRemoved': {
      delete app.networks[ev.network];
      app.notifyRules = app.notifyRules.filter((r) => r.network !== ev.network);
      if (app.current?.network === ev.network) {
        const first = networkList()[0];
        app.current = first ? { network: first.id, buffer: fold(SERVER_BUFFER) } : null;
      }
      break;
    }
    case 'status': {
      const n = app.networks[ev.network];
      if (!n) return;
      n.status = ev.status;
      if (ev.status.nick) n.nick = ev.status.nick;
      if (ev.status.state === 'connecting') n.untrusted = null;
      if (ev.status.state !== 'connected') {
        n.away = false;
        n.online = [];
        n.replies = false;
        n.reactions = false;
        n.typing = false;
        n.redaction = false;
        n.multiline = null;
        n.bouncer = false;
        for (const b of Object.values(n.buffers)) {
          b.typing = {};
          b.joined = false;
          b.users = [];
        }
      }
      break;
    }
    case 'features': {
      const n = app.networks[ev.network];
      if (!n) return;
      n.replies = ev.replies;
      n.reactions = ev.reactions;
      n.typing = ev.typing;
      n.redaction = ev.redaction;
      n.multiline = ev.multiline ?? null;
      n.bouncer = ev.bouncer ?? false;
      break;
    }
    case 'redacted': {
      const b = ensureBuffer(ev.network, ev.buffer);
      const line = b?.lines.findLast((l) => l.msgid === ev.msgid);
      if (line) {
        line.redacted = true;
        line.text = '';
        line.reactions = [];
        line.redactedBy = ev.by;
      }
      break;
    }
    case 'redactFailed':
      localLine(ev.network, ev.buffer, `Couldn't delete that message: ${ev.reason}`);
      break;
    case 'typing': {
      const b = ensureBuffer(ev.network, ev.buffer);
      if (b) setTyping(ev.network, b, ev.nick, ev.state);
      break;
    }
    case 'reaction': {
      const b = ensureBuffer(ev.network, ev.buffer);
      // Not loaded: it's stored, and comes back with that page of history.
      const line = b?.lines.findLast((l) => l.msgid === ev.msgid);
      if (line) applyReaction(line, ev.nick, ev.emoji, ev.remove);
      break;
    }
    case 'presence': {
      const n = app.networks[ev.network];
      if (!n) return;
      const key = fold(ev.nick);
      n.online = n.online.filter((o) => fold(o) !== key);
      if (ev.online) n.online.push(ev.nick);
      break;
    }
    case 'untrustedCertificate': {
      const n = app.networks[ev.network];
      if (n) n.untrusted = { fingerprint: ev.fingerprint, reason: ev.reason };
      break;
    }
    case 'readMarker': {
      // Read here or on another of your clients.
      const b = ensureBuffer(ev.network, ev.buffer);
      if (!b || ev.time <= (b.readTime ?? 0)) return;
      b.readTime = ev.time;
      const newest = b.lines.at(-1)?.time ?? 0;
      if (ev.time >= newest) {
        b.unread = 0;
        b.highlight = false;
      } else if (b.lines.length && b.lines[0].time <= ev.time) {
        const left = b.lines.filter((l) => l.time > ev.time && isChat(l) && !l.own);
        b.unread = left.length;
        b.highlight = left.some((l) => l.highlight);
      }
      break;
    }
    case 'networkName': {
      const n = app.networks[ev.network];
      if (n) n.serverName = ev.name;
      break;
    }
    case 'nick': {
      const n = app.networks[ev.network];
      if (n) n.nick = ev.nick;
      break;
    }
    case 'ownAway': {
      const n = app.networks[ev.network];
      if (n) n.away = ev.away;
      break;
    }
    case 'joined': {
      const b = ensureBuffer(ev.network, ev.channel);
      if (!b) return;
      b.joined = true;
      // Switch to channels the user just joined, not ones rejoined on reconnect.
      if (pendingJoins.delete(fold(ev.channel))) select(ev.network, ev.channel);
      break;
    }
    case 'parted': {
      const b = ensureBuffer(ev.network, ev.channel);
      if (b) {
        b.joined = false;
        b.users = [];
      }
      break;
    }
    case 'bufferOpened':
      select(ev.network, ev.buffer);
      break;
    case 'pluginsChanged':
      reloadPlugins();
      break;
    case 'bufferClosed': {
      const n = app.networks[ev.network];
      if (!n) return;
      const key = fold(ev.buffer);
      delete n.buffers[key];
      if (app.current?.network === ev.network && app.current?.buffer === key) select(ev.network, SERVER_BUFFER);
      break;
    }
    case 'users': {
      const b = ensureBuffer(ev.network, ev.channel);
      if (b) b.users = ev.users;
      break;
    }
    case 'topic': {
      const b = ensureBuffer(ev.network, ev.channel);
      if (b) b.topic = ev.topic;
      break;
    }
    case 'olderHistory': {
      olderWaiting.get(olderKey(ev.network, ev.buffer))?.resolve(ev);
      break;
    }
    case 'line': {
      const b = ensureBuffer(ev.network, ev.buffer);
      if (!b) return;
      pushLine(b, ev);
      // Whoever just spoke has stopped typing.
      if (ev.nick && !ev.history && isChat(ev)) setTyping(ev.network, b, ev.nick, 'done');
      const older = ev.history && olderWaiting.has(olderKey(ev.network, b.name));
      const seen = isCurrent(ev.network, ev.buffer) && windowFocused();
      if (older) {
        // Scrolled-back history: nothing new to read.
      } else if (seen) markRead(ev.network, b);
      else if (isChat(ev) && !ev.own && ev.time > (b.readTime ?? 0)) {
        b.unread += 1;
        if (ev.highlight) b.highlight = true;
      }
      // A brand-new buffer's history is the lines it just got. (Not for chat
      // history: the buffer may have older stored lines still to load.)
      if (!b.historyLoaded && !ev.history && b.lines.length === 1) b.historyLoaded = true;
      break;
    }
  }
}

/** Channels the user asked to join, so we switch to them when they open. */
export const pendingJoins = new Set();

/** Loads the snapshot and starts listening. Events that arrive while the
 *  snapshot loads are queued and applied after it, so none are lost. */
export async function init() {
  const queued = [];
  let live = false;
  await listen('core-event', (e) => (live ? applyEvent(e.payload) : queued.push(e.payload)));
  await loadAppearance().catch((e) => console.error('could not load the appearance', e));
  reloadPlugins();
  try {
    const snap = await invoke('snapshot');
    for (const net of snap.networks) {
      const n = ensureNetwork({ id: net.id, settings: net.settings, hasSaslPassword: net.hasSaslPassword, hasServerPassword: net.hasServerPassword });
      n.status = net.status;
      n.nick = net.nick;
      n.serverName = net.serverName;
      n.online = net.online ?? [];
      n.replies = net.replies ?? false;
      n.reactions = net.reactions ?? false;
      n.typing = net.typing ?? false;
      n.redaction = net.redaction ?? false;
      n.multiline = net.multiline ?? null;
      n.bouncer = net.bouncer ?? false;
      n.away = net.away ?? false;
      for (const ch of net.joined) ensureBuffer(n.id, ch).joined = true;
    }
    for (const info of snap.buffers) {
      const b = ensureBuffer(info.network, info.name);
      if (!b) continue;
      b.readTime = info.readTime ?? null;
      b.unread = info.unread ?? 0;
      b.highlight = (info.highlights ?? 0) > 0;
    }
    const first = networkList()[0];
    if (first && !app.current) select(first.id, SERVER_BUFFER);
  } catch (e) {
    app.error = String(e);
  }
  live = true;
  queued.forEach(applyEvent);
  app.ready = true;
}

// Mark the current buffer read when the window regains focus.
if (typeof window !== 'undefined') {
  window.addEventListener('focus', () => {
    const b = currentBuffer();
    if (b) markRead(app.current.network, b);
  });
}

/** How often, at most, to tell the core you're using the window. Auto-away
 *  goes by minutes, and coming back is always more than this after the last
 *  report, so it's sent at once. */
const ACTIVITY_EVERY_MS = 30_000;
let lastActivity = 0;

function activity() {
  const now = Date.now();
  if (now - lastActivity < ACTIVITY_EVERY_MS) return;
  lastActivity = now;
  invoke('activity').catch((e) => console.warn('activity failed', e));
}

if (typeof window !== 'undefined') {
  for (const type of ['keydown', 'pointerdown', 'wheel', 'focus']) {
    window.addEventListener(type, activity, { capture: true, passive: true });
  }
}
