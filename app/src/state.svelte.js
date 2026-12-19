// UI state, built from the core's snapshot and events (crates/core/src/events.rs).

import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { fold } from './lib/irc-format.js';

export const SERVER_BUFFER = '*server*';
const MAX_LINES = 3000;
const PAGE = 200;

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
});

/** Opens settings, optionally at a network's form (`network: null` adds one). */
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
      historyLoaded: name === SERVER_BUFFER, // the server buffer isn't stored
      noMoreHistory: name === SERVER_BUFFER,
      loadingHistory: false,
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

export function networkList() {
  return Object.values(app.networks).sort((a, b) => a.id - b.id);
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
  b.unread = 0;
  b.highlight = false;
  if (!b.historyLoaded) loadHistory(networkId, b);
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
  return { ...l, uid: nextUid++ };
}

/** Loads a page of older history into a buffer. */
export async function loadHistory(networkId, b) {
  if (b.loadingHistory || b.noMoreHistory) return 0;
  b.loadingHistory = true;
  try {
    // Ask for messages older than the oldest one shown (live lines are stored
    // too, so this never duplicates).
    const before = b.lines.length ? b.lines[0].time : null;
    const rows = await invoke('backlog', { network: networkId, buffer: b.name, before, limit: PAGE });
    if (rows.length) b.lines.unshift(...rows.map(toLine));
    if (rows.length < PAGE) b.noMoreHistory = true;
    b.historyLoaded = true;
    return rows.length;
  } catch (e) {
    localLine(networkId, b.name, `Couldn't load history: ${e}`);
    return 0;
  } finally {
    b.loadingHistory = false;
  }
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
  b.lines.splice(i, 0, toLine(line));
  if (b.lines.length > MAX_LINES) {
    b.lines.splice(0, b.lines.length - MAX_LINES);
    b.noMoreHistory = false; // trimmed lines can be loaded again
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
        n.online = [];
        for (const b of Object.values(n.buffers)) {
          b.joined = false;
          b.users = [];
        }
      }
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
    case 'line': {
      const b = ensureBuffer(ev.network, ev.buffer);
      if (!b) return;
      pushLine(b, ev);
      const chatty = ev.kind === 'message' || ev.kind === 'action' || ev.kind === 'notice';
      const seen = isCurrent(ev.network, ev.buffer) && windowFocused();
      if (chatty && !ev.own && !seen) {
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
  try {
    const snap = await invoke('snapshot');
    for (const net of snap.networks) {
      const n = ensureNetwork({ id: net.id, settings: net.settings, hasSaslPassword: net.hasSaslPassword, hasServerPassword: net.hasServerPassword });
      n.status = net.status;
      n.nick = net.nick;
      n.serverName = net.serverName;
      n.online = net.online ?? [];
      for (const ch of net.joined) ensureBuffer(n.id, ch).joined = true;
    }
    for (const b of snap.buffers) ensureBuffer(b.network, b.name);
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
    if (b) {
      b.unread = 0;
      b.highlight = false;
    }
  });
}
