<script>
  import { tick, untrack } from 'svelte';
  import { invoke } from '@tauri-apps/api/core';
  import { formatTime } from '../lib/theme.js';
  import { app, loadHistory, nickTint } from '../state.svelte.js';
  import { fold } from '../lib/irc-format.js';
  import RichText from './RichText.svelte';

  let { networkId, buffer, onnick, onreply } = $props();

  const QUICK_REACTIONS = ['👍', '❤️', '😂', '🎉', '😮', '😢', '👀', '🙏'];
  const net = $derived(app.networks[networkId]);
  const isChatLine = (l) => l.kind === 'message' || l.kind === 'action' || l.kind === 'notice';
  /** The line whose emoji picker is open (by uid). */
  let picking = $state(null);
  /** The line whose Delete is waiting for a second click (by uid). */
  let confirming = $state(null);

  /** Channel operators may delete anyone's message (if the server agrees). */
  const amOp = $derived(
    !!net?.nick && buffer.users.some((u) => fold(u.nick) === fold(net.nick) && /[~&@]/.test(u.prefix)),
  );
  const canDelete = (line) => net?.redaction && (line.own || amOp);

  async function redact(line) {
    if (confirming !== line.uid) {
      confirming = line.uid;
      return;
    }
    confirming = null;
    try {
      await invoke('redact', { network: networkId, buffer: buffer.name, msgid: line.msgid, reason: null });
    } catch (e) {
      console.warn('redact failed', e);
    }
  }

  /** Reactions grouped by emoji: [{ emoji, nicks, mine }]. */
  function grouped(reactions) {
    const groups = new Map();
    for (const r of reactions) {
      const g = groups.get(r.emoji) ?? { emoji: r.emoji, nicks: [], mine: false };
      g.nicks.push(r.nick);
      if (net?.nick && fold(r.nick) === fold(net.nick)) g.mine = true;
      groups.set(r.emoji, g);
    }
    return [...groups.values()];
  }

  async function react(line, emoji, remove = false) {
    picking = null;
    try {
      await invoke('react', { network: networkId, buffer: buffer.name, msgid: line.msgid, emoji, remove });
    } catch (e) {
      console.warn('react failed', e);
    }
  }

  const parentOf = (line) => (line.replyTo ? buffer.lines.findLast((l) => l.msgid === line.replyTo) : null);

  function showParent(msgid) {
    const el = scroller?.querySelector(`[data-msgid="${CSS.escape(msgid)}"]`);
    if (!el) return;
    el.scrollIntoView({ block: 'center', behavior: 'smooth' });
    el.classList.add('flash');
    setTimeout(() => el.classList.remove('flash'), 1200);
  }

  let scroller = $state();
  let stickToBottom = true;

  // The first unread message from someone else, where "New messages" goes.
  const firstUnread = $derived(
    buffer.markerAt == null
      ? -1
      : buffer.lines.findIndex(
          (l) => l.time > buffer.markerAt && !l.own && (l.kind === 'message' || l.kind === 'action' || l.kind === 'notice'),
        ),
  );

  // New buffer: jump to the bottom, or to "New messages" if it's further up.
  $effect(() => {
    buffer.key;
    networkId;
    stickToBottom = true;
    tick().then(() => {
      scrollToBottom();
      const divider = scroller?.querySelector('.unread');
      if (divider && divider.offsetTop < scroller.scrollTop) {
        divider.scrollIntoView({ block: 'start' });
        stickToBottom = false;
      }
    });
  });

  // New lines: stay at the bottom unless the user scrolled up.
  $effect(() => {
    buffer.lines.length;
    if (stickToBottom) tick().then(scrollToBottom);
  });

  // Too few lines to scroll means no scroll to load older ones: load now.
  // (Only lines and the end of history are tracked, so a load that adds
  // nothing, say while disconnected, doesn't run again.)
  $effect(() => {
    buffer.lines.length;
    buffer.noMoreHistory;
    untrack(() =>
      tick().then(() => {
        if (scroller && scroller.scrollHeight <= scroller.clientHeight && buffer.historyLoaded) onScroll();
      }),
    );
  });

  function scrollToBottom() {
    if (scroller) scroller.scrollTop = scroller.scrollHeight;
  }

  async function onScroll() {
    stickToBottom = scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight < 40;
    if (scroller.scrollTop < 200 && !buffer.loadingHistory && !buffer.noMoreHistory) {
      // Keep the visible lines in place while older ones are added above.
      const before = scroller.scrollHeight;
      const added = await loadHistory(networkId, buffer);
      if (added) {
        await tick();
        scroller.scrollTop += scroller.scrollHeight - before;
      }
    }
  }

  const dayKey = (ms) => new Date(ms).toDateString();
  function dayLabel(ms) {
    const d = new Date(ms);
    const today = new Date();
    const yesterday = new Date(Date.now() - 86_400_000);
    if (d.toDateString() === today.toDateString()) return 'Today';
    if (d.toDateString() === yesterday.toDateString()) return 'Yesterday';
    return d.toLocaleDateString([], { weekday: 'long', month: 'long', day: 'numeric', year: 'numeric' });
  }
  const time = (ms) => formatTime(ms, app.appearance);
</script>

<div class="lines" bind:this={scroller} onscroll={onScroll}>
  {#if buffer.noMoreHistory && buffer.lines.length && buffer.name !== '*server*'}
    <div class="start">Beginning of history</div>
  {:else if buffer.loadingHistory}
    <div class="start">Loading…</div>
  {/if}
  {#each buffer.lines as line, i (line.uid)}
    {#if i === 0 || dayKey(buffer.lines[i - 1].time) !== dayKey(line.time)}
      <div class="day"><span>{dayLabel(line.time)}</span></div>
    {/if}
    {#if i === firstUnread}
      <div class="unread" role="separator" aria-label="New messages"><span>New messages</span></div>
    {/if}
    {@const parent = parentOf(line)}
    {#if line.replyTo && isChatLine(line)}
      <button
        class="reply-quote"
        disabled={!parent}
        title={parent ? 'Show the message this replies to' : 'Replying to an earlier message (scroll up to load it)'}
        onclick={() => showParent(line.replyTo)}
      >
        ↪ {#if parent?.redacted}a deleted message{:else if parent}<span style:color={nickTint(parent.nick)}>{parent.nick}</span>
          <span class="quote-text">{parent.text}</span>{:else}an earlier message{/if}
      </button>
    {/if}
    <div class="line {line.kind}" class:own={line.own} class:highlight={line.highlight} data-msgid={line.msgid}>
      {#if app.appearance.timestamps !== 'off'}<time title={new Date(line.time).toLocaleString()}>{time(line.time)}</time>{/if}
      {#if line.redacted}
        <button class="nick" style:color={nickTint(line.nick)} onclick={() => onnick?.(line.nick)}>{line.nick}</button>
        <span class="text deleted">
          Message deleted{line.redactedBy && fold(line.redactedBy) !== fold(line.nick ?? '') ? ` by ${line.redactedBy}` : ''}
        </span>
      {:else if line.kind === 'message' || line.kind === 'notice'}
        <button class="nick" style:color={nickTint(line.nick)} onclick={() => onnick?.(line.nick)}>
          {line.kind === 'notice' ? `-${line.nick}-` : line.nick}
        </button>
        <span class="text"><RichText text={line.text} /></span>
      {:else if line.kind === 'action'}
        <span class="text">
          * <button class="nick inline" style:color={nickTint(line.nick)} onclick={() => onnick?.(line.nick)}>{line.nick}</button>
          <RichText text={line.text} />
        </span>
      {:else}
        <span class="text"><RichText text={line.text} /></span>
      {/if}
      {#if line.msgid && !line.redacted && isChatLine(line) && (net?.replies || net?.reactions || canDelete(line))}
        <div
          class="actions"
          class:open={picking === line.uid || confirming === line.uid}
          onmouseleave={() => confirming === line.uid && (confirming = null)}
          role="toolbar"
          tabindex="-1"
        >
          {#if net.reactions}
            <button title="React" aria-label="React" onclick={() => (picking = picking === line.uid ? null : line.uid)}>☺</button>
          {/if}
          {#if net.replies}
            <button title="Reply" aria-label="Reply" onclick={() => onreply?.(line)}>↩</button>
          {/if}
          {#if canDelete(line)}
            <button
              class="delete"
              class:confirm={confirming === line.uid}
              title={confirming === line.uid ? 'Click again to delete it for everyone' : 'Delete'}
              aria-label={confirming === line.uid ? 'Confirm delete' : 'Delete'}
              onclick={() => redact(line)}
            >{confirming === line.uid ? 'Delete?' : '🗑'}</button>
          {/if}
          {#if picking === line.uid}
            <div class="picker" role="menu">
              {#each QUICK_REACTIONS as emoji (emoji)}
                <button role="menuitem" onclick={() => react(line, emoji)}>{emoji}</button>
              {/each}
            </div>
          {/if}
        </div>
      {/if}
    </div>
    {#if line.reactions?.length && !line.redacted}
      <div class="reactions">
        {#each grouped(line.reactions) as g (g.emoji)}
          <button
            class="chip"
            class:mine={g.mine}
            title={g.nicks.join(', ')}
            aria-label={`${g.emoji} ${g.nicks.length}: ${g.nicks.join(', ')}${g.mine ? ' (click to remove yours)' : ''}`}
            aria-pressed={g.mine}
            disabled={!net?.reactions}
            onclick={() => react(line, g.emoji, g.mine)}
          >
            {g.emoji} <span>{g.nicks.length}</span>
          </button>
        {/each}
      </div>
    {/if}
  {/each}
  {#if !buffer.lines.length && !buffer.loadingHistory}
    <div class="empty">No messages yet.</div>
  {/if}
</div>

<style>
  .lines {
    flex: 1;
    font-size: var(--text-size);
    overflow-y: auto;
    /* Older lines are added above: we keep the view in place ourselves. */
    overflow-anchor: none;
    padding: 8px 0;
    min-height: 0;
  }
  .start,
  .empty {
    text-align: center;
    color: var(--fg-faint);
    font-size: 12px;
    padding: 8px;
  }
  .unread {
    display: flex;
    align-items: center;
    gap: 10px;
    margin: 8px 16px 4px;
    color: var(--highlight);
    font-size: 11px;
    font-weight: 600;
  }
  .unread::after {
    content: '';
    flex: 1;
    border-top: 1px solid var(--highlight);
  }
  .day {
    display: flex;
    align-items: center;
    gap: 10px;
    margin: 10px 16px 4px;
    color: var(--fg-faint);
    font-size: 11px;
    font-weight: 600;
  }
  .day::before,
  .day::after {
    content: '';
    flex: 1;
    border-top: 1px solid var(--border);
  }
  .line {
    position: relative;
    display: flex;
    gap: 8px;
    padding: var(--line-pad) 16px;
    line-height: 1.45;
  }
  .line:global(.flash) {
    background: var(--highlight-bg);
    transition: background 0.3s;
  }
  .actions {
    position: absolute;
    right: 12px;
    top: -10px;
    display: none;
    gap: 2px;
    padding: 2px;
    background: var(--bg-elevated);
    border: 1px solid var(--border);
    border-radius: 6px;
    z-index: 1;
  }
  .line:hover .actions,
  .actions.open {
    display: flex;
  }
  .actions button,
  .picker button {
    background: none;
    border: 0;
    border-radius: 4px;
    padding: 2px 6px;
    cursor: pointer;
    color: var(--fg-muted);
    font: inherit;
  }
  .actions button:hover,
  .picker button:hover {
    background: var(--bg-hover, var(--border));
    color: var(--fg);
  }
  .picker {
    position: absolute;
    right: 0;
    top: 100%;
    margin-top: 4px;
    display: flex;
    padding: 4px;
    background: var(--bg-elevated);
    border: 1px solid var(--border);
    border-radius: 8px;
    box-shadow: var(--shadow-overlay);
  }
  .picker button {
    font-size: 16px;
  }
  .reply-quote {
    display: flex;
    gap: 6px;
    max-width: 100%;
    margin: 6px 16px 0 60px;
    padding: 0;
    background: none;
    border: 0;
    color: var(--fg-faint);
    font: inherit;
    font-size: 12px;
    text-align: left;
    cursor: pointer;
    white-space: nowrap;
    overflow: hidden;
  }
  .reply-quote:disabled {
    cursor: default;
  }
  .reply-quote span {
    font-weight: 600;
  }
  .reply-quote .quote-text {
    font-weight: normal;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .text.deleted {
    color: var(--fg-faint);
    font-style: italic;
  }
  .actions button.delete.confirm {
    color: var(--error);
    font-weight: 600;
  }
  .reactions {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
    margin: 2px 16px 4px 60px;
  }
  .chip {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 1px 8px;
    border: 1px solid var(--border);
    border-radius: 999px;
    background: var(--bg-elevated);
    color: var(--fg);
    font: inherit;
    font-size: 13px;
    cursor: pointer;
  }
  .chip span {
    font-size: 11px;
    color: var(--fg-muted);
  }
  .chip.mine {
    border-color: var(--accent);
    background: color-mix(in srgb, var(--accent) 15%, transparent);
  }
  .chip:disabled {
    cursor: default;
  }
  .line:hover {
    background: var(--bg-elevated);
  }
  .line.highlight {
    background: var(--highlight-bg);
    box-shadow: inset 3px 0 var(--highlight);
  }
  time {
    color: var(--fg-faint);
    font-size: 0.85em;
    font-variant-numeric: tabular-nums;
    flex-shrink: 0;
    padding-top: 1px;
  }
  .nick {
    font-weight: 600;
    flex-shrink: 0;
    background: none;
    border: 0;
    padding: 0;
    cursor: pointer;
    font: inherit;
    font-weight: 600;
  }
  .nick.inline {
    display: inline;
  }
  .nick:hover {
    text-decoration: underline;
  }
  .text {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    min-width: 0;
  }
  .line.notice .text {
    font-style: italic;
  }
  .line:not(.message):not(.action):not(.notice):not(.error) .text {
    color: var(--fg-muted);
    font-size: 13px;
  }
  .line.error .text {
    color: var(--error);
  }
</style>
