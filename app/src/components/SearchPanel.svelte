<script>
  import { invoke } from '@tauri-apps/api/core';
  import { app, currentBuffer, displayName, select, SERVER_BUFFER } from '../state.svelte.js';
  import RichText from './RichText.svelte';

  let { onclose } = $props();

  let query = $state('');
  let scope = $state(currentBuffer() && currentBuffer().name !== SERVER_BUFFER ? 'buffer' : 'all');
  let results = $state([]);
  let searching = $state(false);
  let error = $state('');
  let input;
  let timer;
  let latest = 0;

  $effect(() => input?.focus());

  // Search as you type, after a short pause.
  $effect(() => {
    const q = query.trim();
    const sc = scope;
    clearTimeout(timer);
    if (!q) {
      results = [];
      return;
    }
    timer = setTimeout(() => run(q, sc), 200);
  });

  async function run(q, sc) {
    const id = ++latest;
    searching = true;
    error = '';
    const b = currentBuffer();
    try {
      const rows = await invoke('search', {
        query: q,
        network: sc === 'buffer' ? app.current?.network : null,
        buffer: sc === 'buffer' ? b?.name : null,
      });
      if (id === latest) results = rows;
    } catch (e) {
      if (id === latest) error = String(e);
    } finally {
      if (id === latest) searching = false;
    }
  }

  function open(r) {
    select(r.network, r.buffer);
    onclose();
  }

  function when(ms) {
    const d = new Date(ms);
    const sameDay = d.toDateString() === new Date().toDateString();
    return sameDay
      ? d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })
      : d.toLocaleDateString([], { month: 'short', day: 'numeric', year: 'numeric' });
  }

  function onkeydown(e) {
    if (e.key === 'Escape') onclose();
  }
</script>

<svelte:window {onkeydown} />

<aside class="search">
  <div class="bar">
    <input bind:this={input} bind:value={query} placeholder="Search messages" />
    <button class="close" onclick={onclose} title="Close (Esc)">✕</button>
  </div>
  <div class="scope">
    <label><input type="radio" bind:group={scope} value="buffer" disabled={!currentBuffer() || currentBuffer().name === SERVER_BUFFER} /> This buffer</label>
    <label><input type="radio" bind:group={scope} value="all" /> Everywhere</label>
  </div>
  <div class="results">
    {#if error}
      <p class="note error">{error}</p>
    {:else if searching && !results.length}
      <p class="note">Searching…</p>
    {:else if query.trim() && !results.length}
      <p class="note">No messages found.</p>
    {:else if !query.trim()}
      <p class="note">Type a word or a nick. All words must match; the last one can be partial.</p>
    {/if}
    {#each results as r (r.id)}
      <button class="result" onclick={() => open(r)}>
        <div class="meta">
          <span class="where">{r.buffer}{#if scope === 'all' && app.networks[r.network]} · {displayName(app.networks[r.network])}{/if}</span>
          <span class="when">{when(r.time)}</span>
        </div>
        <div class="text">{#if r.nick}<strong>{r.nick}</strong> {/if}<RichText text={r.text} /></div>
      </button>
    {/each}
  </div>
</aside>

<style>
  .search {
    width: 340px;
    border-left: 1px solid var(--border);
    background: var(--bg-sidebar);
    display: flex;
    flex-direction: column;
    min-height: 0;
  }
  .bar {
    display: flex;
    gap: 6px;
    padding: 10px;
  }
  .bar input {
    flex: 1;
    background: var(--bg-elevated);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 7px 9px;
    outline: none;
  }
  .bar input:focus {
    border-color: var(--accent);
  }
  .close {
    background: none;
    border: 0;
    color: var(--fg-muted);
    cursor: pointer;
    padding: 0 6px;
  }
  .scope {
    display: flex;
    gap: 14px;
    padding: 0 12px 8px;
    font-size: 12px;
    color: var(--fg-muted);
  }
  .scope label {
    display: flex;
    gap: 4px;
    align-items: center;
  }
  .results {
    overflow-y: auto;
    flex: 1;
    padding: 0 6px 10px;
  }
  .note {
    color: var(--fg-muted);
    font-size: 13px;
    padding: 6px;
  }
  .note.error {
    color: var(--error);
  }
  .result {
    display: block;
    width: 100%;
    text-align: left;
    background: none;
    border: 0;
    border-radius: var(--radius);
    padding: 8px;
    cursor: pointer;
  }
  .result:hover {
    background: var(--bg-hover);
  }
  .meta {
    display: flex;
    justify-content: space-between;
    font-size: 11px;
    color: var(--fg-faint);
    margin-bottom: 2px;
  }
  .text {
    font-size: 13px;
    overflow-wrap: anywhere;
    display: -webkit-box;
    -webkit-line-clamp: 3;
    line-clamp: 3;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }
</style>
