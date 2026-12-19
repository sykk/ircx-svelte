<script>
  import { invoke } from '@tauri-apps/api/core';
  import { onMount, tick } from 'svelte';
  import BellIcon from './components/BellIcon.svelte';
  import MessageList from './components/MessageList.svelte';
  import RichText from './components/RichText.svelte';
  import SearchPanel from './components/SearchPanel.svelte';
  import SettingsOverlay from './components/settings/SettingsOverlay.svelte';
  import { fold } from './lib/irc-format.js';
  import { applyAppearance, onSystemScheme } from './lib/theme.js';
  import {
    app,
    currentBuffer,
    currentNetwork,
    displayName,
    init,
    isChannel,
    localLine,
    networkList,
    nickTint,
    notifyLevel,
    openSettings,
    pendingJoins,
    pluginCommands,
    presence,
    prettyFingerprint,
    select,
    selectRelative,
    SERVER_BUFFER,
    sortedBuffers,
  } from './state.svelte.js';

  const COMMANDS = ['away', 'back', 'close', 'connect', 'invite', 'join', 'kick', 'me', 'mode', 'monitor', 'msg', 'nick', 'notice', 'part', 'query', 'quit', 'raw', 'topic', 'whois'];

  let trusting = $state(false);
  let showSearch = $state(false);
  let showUsers = $state(true);
  let input = $state('');
  let inputEl = $state();
  let confirmLines = $state(0);
  /** The message being replied to: { network, key, msgid, nick, text }. */
  let replyTo = $state(null);
  // A reply belongs to the buffer it was started in.
  const replying = $derived(
    replyTo && net && buf && replyTo.network === net.id && replyTo.key === buf.key && net.replies ? replyTo : null,
  );

  // ---- typing notifications (IRCv3 +typing) ----
  const TYPING_EVERY = 3_000; // at most one "active" per 3s
  const TYPING_PAUSE = 5_000; // quiet this long: "paused"
  /** What we last told a buffer: { network, buffer, state, at }. */
  let told = null;
  let pauseTimer;

  function tell(state) {
    clearTimeout(pauseTimer);
    if (!told) return;
    invoke('typing', { network: told.network, buffer: told.buffer, state }).catch(() => {});
    if (state === 'done') told = null;
    else told = { ...told, state, at: Date.now() };
  }

  function onTyping() {
    if (!net?.typing || !buf || buf.name === SERVER_BUFFER) return;
    const composing = input.trim() && !input.startsWith('/');
    if (!composing) {
      if (told) tell('done');
      return;
    }
    if (told && (told.network !== net.id || told.buffer !== buf.name)) tell('done');
    if (!told || told.state !== 'active' || Date.now() - told.at >= TYPING_EVERY) {
      told = { network: net.id, buffer: buf.name, state: null, at: 0 };
      tell('active');
    }
    clearTimeout(pauseTimer);
    pauseTimer = setTimeout(() => tell('paused'), TYPING_PAUSE);
  }

  // Leaving a conversation mid-sentence: tell it we've stopped.
  $effect(() => {
    const here = net && buf ? `${net.id}/${buf.name}` : null;
    if (told && `${told.network}/${told.buffer}` !== here) tell('done');
  });

  const typingNow = $derived(Object.entries(buf?.typing ?? {}).filter(([, s]) => s === 'active').map(([n]) => n));
  function typingText(nicks) {
    if (nicks.length === 1) return `${nicks[0]} is typing…`;
    if (nicks.length === 2) return `${nicks[0]} and ${nicks[1]} are typing…`;
    if (nicks.length === 3) return `${nicks[0]}, ${nicks[1]} and ${nicks[2]} are typing…`;
    return 'Several people are typing…';
  }

  function startReply(line) {
    replyTo = { network: net.id, key: buf.key, msgid: line.msgid, nick: line.nick, text: line.text };
    inputEl?.focus();
  }
  let history = [];
  let historyPos = -1;
  let completion = null;

  const net = $derived(currentNetwork());
  const buf = $derived(currentBuffer());

  onMount(async () => {
    await init();
    if (!networkList().length) openSettings('networks', { network: null });
  });

  // The look follows the Appearance settings, and the desktop's light or
  // dark for the System theme.
  let schemeChanged = $state(0);
  onMount(() => onSystemScheme(() => schemeChanged++));
  $effect(() => {
    schemeChanged;
    applyAppearance($state.snapshot(app.appearance), $state.snapshot(app.themes));
  });

  // Focus the input when switching buffers.
  $effect(() => {
    app.current;
    tick().then(() => inputEl?.focus());
  });

  function statusText(n) {
    const s = n.status;
    if (s.state === 'connected') return '';
    if (s.state === 'connecting') return 'Connecting…';
    if (s.state === 'reconnecting') return `Reconnecting in ${Math.max(1, Math.round(s.delayMs / 1000))}s (attempt ${s.attempt})`;
    return s.error ? `Disconnected: ${s.error}` : 'Disconnected';
  }

  async function toggleConnection(n) {
    const cmd = n.status.state === 'disconnected' ? 'connect_network' : 'disconnect_network';
    try {
      await invoke(cmd, { network: n.id });
    } catch (e) {
      localLine(n.id, SERVER_BUFFER, String(e));
    }
  }

  async function closeBuffer(n, b) {
    try {
      await invoke('close_buffer', { network: n.id, buffer: b.name });
    } catch (e) {
      localLine(n.id, b.name, String(e));
    }
  }

  async function send() {
    const text = input;
    if (!text.trim() || !app.current || !buf) return;
    const lines = text.split('\n').filter((l) => l.trim()).length;
    // With multiline support the lines go as one message: nothing to confirm
    // (unless it's over the server's limits and would be split after all).
    const limits = net?.multiline;
    const oneMessage = limits && text.split('\n').length <= limits.maxLines && new TextEncoder().encode(text).length <= limits.maxBytes;
    if (lines > 3 && !oneMessage && confirmLines !== lines && !text.startsWith('/')) {
      confirmLines = lines;
      return;
    }
    confirmLines = 0;
    history.unshift(text);
    history = history.slice(0, 100);
    historyPos = -1;
    input = '';
    // Sending a message ends typing on its own; nothing more to tell.
    clearTimeout(pauseTimer);
    told = null;
    const parent = text.startsWith('/') && !/^\/me\s/i.test(text) ? null : replying?.msgid;
    replyTo = null;
    const join = /^\/(?:join|j)\s+(\S+)/i.exec(text);
    if (join) join[1].split(',').forEach((c) => pendingJoins.add(fold(c)));
    try {
      await invoke('send_input', { network: app.current.network, buffer: buf.name, text, replyTo: parent ?? null });
    } catch (e) {
      localLine(app.current.network, buf.name, String(e));
    }
  }

  function candidates(word) {
    if (word.startsWith('/') && completion === null && input.lastIndexOf(word) === 0) {
      return [...COMMANDS, ...pluginCommands(app.current.network, buf.name)].filter((c) => c.startsWith(word.slice(1).toLowerCase())).map((c) => '/' + c);
    }
    const lw = word.toLowerCase();
    // People who spoke recently first, then everyone else alphabetically.
    const recent = [];
    for (let i = buf.lines.length - 1; i >= 0 && recent.length < 50; i--) {
      const n = buf.lines[i].nick;
      if (n && !recent.includes(n)) recent.push(n);
    }
    const everyone = buf.users.map((u) => u.nick);
    if (!isChannel(buf.name) && buf.name !== SERVER_BUFFER) everyone.push(buf.name);
    const ordered = [...recent.filter((n) => everyone.includes(n)), ...everyone.filter((n) => !recent.includes(n)).sort()];
    const chans = Object.values(net?.buffers ?? {}).filter((b) => isChannel(b.name)).map((b) => b.name);
    return [...ordered, ...chans].filter((n) => n.toLowerCase().startsWith(lw) && n !== net?.nick);
  }

  function complete() {
    const pos = inputEl.selectionStart;
    if (!completion) {
      const word = /(\S*)$/.exec(input.slice(0, pos))[1];
      if (!word) return;
      const matches = candidates(word);
      if (!matches.length) return;
      completion = { start: pos - word.length, end: pos, matches, index: -1 };
    }
    completion.index = (completion.index + 1) % completion.matches.length;
    const match = completion.matches[completion.index];
    const isCommand = match.startsWith('/');
    const suffix = completion.start === 0 && !isCommand && !isChannel(match) ? ': ' : ' ';
    input = input.slice(0, completion.start) + match + suffix + input.slice(completion.end);
    completion.end = completion.start + match.length + suffix.length;
    const caret = completion.end;
    tick().then(() => inputEl.setSelectionRange(caret, caret));
  }

  function onInputKeydown(e) {
    if (e.key === 'Tab') {
      e.preventDefault();
      complete();
      return;
    }
    completion = null;
    if (e.key === 'Enter' && !e.shiftKey) {
      e.preventDefault();
      send();
    } else if (e.key === 'Escape' && confirmLines) {
      confirmLines = 0;
    } else if (e.key === 'Escape' && replying) {
      e.stopPropagation();
      replyTo = null;
    } else if (e.key === 'ArrowUp' && !input.includes('\n') && historyPos + 1 < history.length) {
      input = history[++historyPos];
      e.preventDefault();
    } else if (e.key === 'ArrowDown' && !input.includes('\n') && historyPos >= 0) {
      historyPos -= 1;
      input = historyPos >= 0 ? history[historyPos] : '';
      e.preventDefault();
    }
  }

  // Grow the input with its content, up to a limit.
  $effect(() => {
    input;
    if (!inputEl) return;
    inputEl.style.height = 'auto';
    inputEl.style.height = Math.min(inputEl.scrollHeight, 160) + 'px';
  });

  function insertNick(nick) {
    if (!nick) return;
    input = input ? `${input.trimEnd()} ${nick} ` : `${nick}: `;
    inputEl?.focus();
  }

  async function query(nick) {
    if (!app.current || !nick) return;
    try {
      await invoke('send_input', { network: app.current.network, buffer: SERVER_BUFFER, text: `/query ${nick}` });
    } catch (e) {
      localLine(app.current.network, SERVER_BUFFER, String(e));
    }
  }

  async function trustCertificate(n) {
    trusting = true;
    try {
      await invoke('trust_certificate', { network: n.id, fingerprint: n.untrusted.fingerprint });
    } catch (e) {
      localLine(n.id, SERVER_BUFFER, String(e));
    } finally {
      trusting = false;
    }
  }

  function onWindowKeydown(e) {
    const mod = e.ctrlKey || e.metaKey;
    if (mod && e.key === ',') {
      e.preventDefault();
      if (app.settings) app.settings = null;
      else openSettings();
      return;
    }
    if (app.settings) return;
    if (mod && e.key.toLowerCase() === 'f') {
      e.preventDefault();
      showSearch = !showSearch;
    } else if (e.altKey && (e.key === 'ArrowUp' || e.key === 'ArrowDown')) {
      e.preventDefault();
      selectRelative(e.key === 'ArrowUp' ? -1 : 1);
    }
  }

  const label = (name) => (name === SERVER_BUFFER ? 'Server' : name);

  /** The server a network talks to (for a bouncer network, the bouncer's). */
  function serverTitle(n) {
    const link = n.info.settings.bouncer;
    if (!link) return `${n.info.settings.host}:${n.info.settings.port}`;
    const via = app.networks[link.account];
    return `${link.attrs.host ?? '?'}${link.attrs.port ? `:${link.attrs.port}` : ''} via ${via ? displayName(via) : 'bouncer'}`;
  }
</script>

<svelte:window onkeydown={onWindowKeydown} />

<div class="layout">
  <nav class="sidebar">
    {#each networkList() as n (n.id)}
      <div class="network">
        <span class="dot {n.status.state}" title={statusText(n) || 'Connected'}></span>
        <span class="network-name" title={serverTitle(n)}>{displayName(n)}</span>
        <button class="icon" title={n.status.state === 'disconnected' ? 'Connect' : 'Disconnect'} onclick={() => toggleConnection(n)}>
          {n.status.state === 'disconnected' ? '▶' : '⏻'}
        </button>
        <button class="icon" title="Network settings" onclick={() => openSettings('networks', { network: n.id })}>⚙</button>
      </div>
      {#if statusText(n)}<div class="net-status">{statusText(n)}</div>{/if}
      {#each sortedBuffers(n) as b (b.key)}
        {@const online = b.name !== SERVER_BUFFER && !isChannel(b.name) ? presence(n, b.name) : null}
        {@const muted = b.name !== SERVER_BUFFER && notifyLevel(n.id, b.name) === 'mute'}
        <div
          class="buffer"
          class:active={app.current?.network === n.id && app.current?.buffer === b.key}
          class:parted={isChannel(b.name) && !b.joined}
          class:highlight={b.highlight && !muted}
          class:muted
        >
          <button class="buffer-name" onclick={() => select(n.id, b.name)}>
            <span class="name">
              {#if online !== null}<span class="presence" class:online title={online ? 'Online' : 'Offline'}></span>{/if}{label(b.name)}
            </span>
            {#if muted}<span class="muted-mark" title="Muted"><BellIcon muted size={12} /></span>{/if}
            {#if b.unread}<span class="badge">{b.unread > 99 ? '99+' : b.unread}</span>{/if}
          </button>
          {#if b.name !== SERVER_BUFFER}
            <button class="close" title={b.joined ? 'Leave and close' : 'Close'} onclick={() => closeBuffer(n, b)}>✕</button>
          {/if}
        </div>
      {/each}
    {/each}
    <button class="add" onclick={() => openSettings('networks', { network: null })}>+ Add network</button>
    <span class="spacer"></span>
    <button class="settings-btn" title="Settings (Ctrl+,)" onclick={() => openSettings()}>⚙ Settings</button>
  </nav>

  <main>
    {#if app.error}
      <div class="empty error">Couldn't load your networks: {app.error}</div>
    {:else if buf && net}
      <header>
        <strong class="title">{label(buf.name)}</strong>
        {#if buf.topic}<span class="topic" title={buf.topic}><RichText text={buf.topic} /></span>{:else}<span class="topic"></span>{/if}
        {#if net.nick}<span class="me" title={net.away ? 'The server has you marked away' : undefined}>{net.nick}{#if net.away}<em class="away">· away</em>{/if}</span>{/if}
        <button class="icon" class:on={showSearch} title="Search (Ctrl+F)" onclick={() => (showSearch = !showSearch)}>⌕</button>
        {#if buf.name !== SERVER_BUFFER}
          {@const level = notifyLevel(net.id, buf.name)}
          <button
            class="icon"
            class:on={level !== null}
            title={level === 'mute' ? 'Muted: change notifications' : level === 'all' ? 'Every message notifies: change' : level === 'highlights' ? 'Highlights only: change' : 'Notifications for this conversation'}
            onclick={() => openSettings('notifications', 'here')}><BellIcon muted={level === 'mute'} /></button
          >
        {/if}
        {#if isChannel(buf.name)}
          <button class="icon" class:on={showUsers} title="Toggle user list" onclick={() => (showUsers = !showUsers)}>☰</button>
        {/if}
      </header>
      {#if net.untrusted}
        <div class="cert-banner" role="alert">
          <div>
            <strong>{displayName(net)}'s certificate isn't trusted</strong> ({net.untrusted.reason}).
            Trust it only if you expected this, for example on your own server. SHA-256 fingerprint:
            <code>{prettyFingerprint(net.untrusted.fingerprint)}</code>
          </div>
          <div class="cert-actions">
            <button class="btn primary" disabled={trusting} onclick={() => trustCertificate(net)}>Trust and connect</button>
            <button class="btn secondary" onclick={() => (net.untrusted = null)}>Not now</button>
          </div>
        </div>
      {/if}
      {#key `${net.id}/${buf.key}`}
        <MessageList networkId={net.id} buffer={buf} onnick={insertNick} onreply={startReply} />
      {/key}
      {#if confirmLines}
        <div class="confirm">This will send {confirmLines} lines to {buf.name}. Press Enter again to send, or Esc to cancel.</div>
      {/if}
      <div class="typing" aria-live="polite">{typingNow.length ? typingText(typingNow) : ''}</div>
      {#if replying}
        <div class="replying">
          <span>Replying to <strong>{replying.nick}</strong>: <span class="replying-text">{replying.text}</span></span>
          <button class="btn secondary" title="Cancel the reply (Esc)" onclick={() => (replyTo = null)}>Cancel</button>
        </div>
      {/if}
      <form class="input" onsubmit={(e) => { e.preventDefault(); send(); }}>
        <textarea
          bind:this={inputEl}
          bind:value={input}
          onkeydown={onInputKeydown}
          oninput={onTyping}
          rows="1"
          placeholder={buf.name === SERVER_BUFFER ? 'Type /join #channel or another /command' : `Message ${buf.name}`}
          autocomplete="off"
          spellcheck="true"
        ></textarea>
      </form>
    {:else if app.ready}
      <div class="empty">
        <p>Add a network to start chatting.</p>
        <button class="primary" onclick={() => openSettings('networks', { network: null })}>Add a network</button>
      </div>
    {/if}
  </main>

  {#if showSearch}
    <SearchPanel onclose={() => (showSearch = false)} />
  {:else if showUsers && buf && isChannel(buf.name) && buf.users.length}
    <aside class="users">
      <div class="users-title">{buf.users.length} {buf.users.length === 1 ? 'person' : 'people'}</div>
      {#each buf.users as u (u.nick)}
        <button
          class="user"
          class:away={u.away}
          title={[u.away ? 'Away' : null, u.account ? `Logged in as ${u.account}` : null, 'Click to mention, double-click to message'].filter(Boolean).join('\n')}
          onclick={() => insertNick(u.nick)}
          ondblclick={() => query(u.nick)}
        >
          <span class="prefix">{u.prefix.slice(0, 1)}</span><span style:color={nickTint(u.nick)}>{u.nick}</span>
        </button>
      {/each}
    </aside>
  {/if}
</div>

{#if app.settings}
  <SettingsOverlay />
{/if}

<style>
  .layout {
    display: grid;
    grid-template-columns: var(--sidebar-width) 1fr auto;
    height: 100%;
  }

  .sidebar {
    background: var(--bg-sidebar);
    border-right: 1px solid var(--border);
    padding: 8px;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 1px;
  }
  .network {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 12px 4px 4px 8px;
    font-size: 12px;
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: var(--fg-muted);
  }
  .network-name {
    flex: 1;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .net-status {
    font-size: 11px;
    color: var(--fg-faint);
    padding: 0 8px 4px 22px;
    overflow-wrap: anywhere;
  }
  .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--fg-faint);
    flex-shrink: 0;
  }
  .dot.connected {
    background: var(--ok);
  }
  .dot.connecting,
  .dot.reconnecting {
    background: var(--warn);
  }
  .icon {
    background: none;
    border: 0;
    color: var(--fg-faint);
    cursor: pointer;
    padding: 2px 4px;
    border-radius: 4px;
    font-size: 13px;
    line-height: 1;
  }
  .icon:hover,
  .icon.on {
    color: var(--fg);
    background: var(--bg-hover);
  }
  .buffer {
    display: flex;
    align-items: center;
    border-radius: var(--radius);
    color: var(--fg-muted);
  }
  .buffer:hover {
    background: var(--bg-hover);
    color: var(--fg);
  }
  .buffer.active {
    background: var(--bg-active);
    color: var(--fg);
  }
  .buffer.parted {
    opacity: 0.5;
  }
  .buffer.highlight {
    color: var(--fg);
    font-weight: 600;
  }
  .buffer-name {
    flex: 1;
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 6px;
    background: none;
    border: 0;
    padding: 5px 4px 5px 10px;
    text-align: left;
    color: inherit;
    cursor: pointer;
    min-width: 0;
  }
  .name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .close {
    visibility: hidden;
    background: none;
    border: 0;
    color: var(--fg-faint);
    cursor: pointer;
    padding: 2px 8px 2px 2px;
    font-size: 11px;
  }
  .buffer:hover .close {
    visibility: visible;
  }
  .close:hover {
    color: var(--fg);
  }
  .badge {
    background: var(--fg-faint);
    color: var(--bg);
    border-radius: 9px;
    padding: 0 6px;
    font-size: 11px;
    font-weight: 600;
    flex-shrink: 0;
  }
  .highlight .badge {
    background: var(--highlight);
    color: white;
  }
  .buffer.muted .name {
    opacity: 0.7;
  }
  .muted .badge {
    background: none;
    color: var(--fg-faint);
    font-weight: 400;
    padding: 0;
  }
  .muted-mark {
    display: flex;
    margin-left: auto;
    color: var(--fg-faint);
    flex-shrink: 0;
  }
  .add {
    margin-top: 14px;
    background: none;
    border: 1px dashed var(--border);
    border-radius: var(--radius);
    padding: 6px;
    color: var(--fg-muted);
    cursor: pointer;
  }
  .spacer {
    flex: 1;
    min-height: 12px;
  }
  .settings-btn {
    background: none;
    border: 0;
    border-radius: var(--radius);
    padding: 6px 8px;
    color: var(--fg-muted);
    text-align: left;
    cursor: pointer;
  }
  .settings-btn:hover {
    background: var(--bg-hover);
    color: var(--fg);
  }
  .presence {
    display: inline-block;
    width: 7px;
    height: 7px;
    margin-right: 6px;
    border-radius: 50%;
    border: 1.5px solid var(--fg-faint);
    vertical-align: 1px;
  }
  .presence.online {
    background: var(--ok);
    border-color: var(--ok);
  }
  .cert-banner {
    display: flex;
    align-items: center;
    gap: 16px;
    margin: 10px 16px 0;
    padding: 10px 12px;
    border: 1px solid var(--warn);
    border-radius: var(--radius);
    background: var(--bg-elevated);
    font-size: 13px;
  }
  .cert-banner code {
    font-family: var(--font-mono);
    font-size: 11px;
    overflow-wrap: anywhere;
  }
  .cert-actions {
    display: flex;
    gap: 8px;
    flex-shrink: 0;
  }
  .add:hover {
    color: var(--fg);
    border-color: var(--fg-faint);
  }

  main {
    display: flex;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
  }
  header {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 10px 12px 10px 16px;
    border-bottom: 1px solid var(--border);
  }
  .title {
    white-space: nowrap;
  }
  .topic {
    color: var(--fg-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    flex: 1;
    font-size: 13px;
  }
  .me {
    color: var(--fg-faint);
    font-size: 12px;
  }
  .me .away {
    margin-left: 4px;
    font-style: normal;
    color: var(--warn, var(--fg-muted));
  }
  .typing {
    min-height: 18px;
    padding: 0 16px;
    color: var(--fg-faint);
    font-size: 12px;
    font-style: italic;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .replying {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 6px 16px;
    border-top: 1px solid var(--border);
    color: var(--fg-muted);
    font-size: 13px;
  }
  .replying > span {
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
  }
  .replying .btn {
    padding: 2px 10px;
    font-size: 12px;
  }
  .confirm {
    margin: 0 16px;
    padding: 8px 10px;
    border-radius: var(--radius);
    background: var(--bg-elevated);
    border: 1px solid var(--warn);
    font-size: 13px;
  }
  .input {
    padding: 10px 16px 14px;
  }
  textarea {
    width: 100%;
    resize: none;
    background: var(--bg-elevated);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 9px 12px;
    outline: none;
    font: inherit;
    line-height: 1.4;
    display: block;
  }
  textarea:focus {
    border-color: var(--accent);
  }
  .empty {
    margin: auto;
    color: var(--fg-muted);
    text-align: center;
  }
  .empty.error {
    color: var(--error);
  }
  .primary {
    background: var(--accent);
    color: white;
    border: 0;
    border-radius: var(--radius);
    padding: 8px 16px;
    cursor: pointer;
  }

  .users {
    width: 190px;
    background: var(--bg-sidebar);
    border-left: 1px solid var(--border);
    padding: 12px 6px;
    overflow-y: auto;
  }
  .users-title {
    font-size: 12px;
    font-weight: 600;
    text-transform: uppercase;
    color: var(--fg-muted);
    padding: 0 8px 8px;
  }
  .user {
    display: block;
    width: 100%;
    text-align: left;
    background: none;
    border: 0;
    border-radius: 4px;
    padding: 2px 8px;
    cursor: pointer;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .user:hover {
    background: var(--bg-hover);
  }
  .user.away {
    opacity: 0.45;
  }
  .prefix {
    display: inline-block;
    min-width: 12px;
    color: var(--fg-faint);
  }
</style>
