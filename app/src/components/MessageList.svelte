<script>
  import { tick } from 'svelte';
  import { loadHistory } from '../state.svelte.js';
  import { nickColor } from '../lib/irc-format.js';
  import RichText from './RichText.svelte';

  let { networkId, buffer, onnick } = $props();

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
  const time = (ms) => new Date(ms).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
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
    <div class="line {line.kind}" class:own={line.own} class:highlight={line.highlight}>
      <time title={new Date(line.time).toLocaleString()}>{time(line.time)}</time>
      {#if line.kind === 'message' || line.kind === 'notice'}
        <button class="nick" style:color={nickColor(line.nick)} onclick={() => onnick?.(line.nick)}>
          {line.kind === 'notice' ? `-${line.nick}-` : line.nick}
        </button>
        <span class="text"><RichText text={line.text} /></span>
      {:else if line.kind === 'action'}
        <span class="text">
          * <button class="nick inline" style:color={nickColor(line.nick)} onclick={() => onnick?.(line.nick)}>{line.nick}</button>
          <RichText text={line.text} />
        </span>
      {:else}
        <span class="text"><RichText text={line.text} /></span>
      {/if}
    </div>
  {/each}
  {#if !buffer.lines.length && !buffer.loadingHistory}
    <div class="empty">No messages yet.</div>
  {/if}
</div>

<style>
  .lines {
    flex: 1;
    overflow-y: auto;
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
    display: flex;
    gap: 8px;
    padding: 2px 16px;
    line-height: 1.45;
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
    font-size: 12px;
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
