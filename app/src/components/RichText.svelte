<script>
  import { openUrl } from '@tauri-apps/plugin-opener';
  import { parseIrc, segmentStyle } from '../lib/irc-format.js';
  import { app } from '../state.svelte.js';

  let { text } = $props();
  const segments = $derived(parseIrc(text));
  // With IRC formatting off, colours and emphasis are dropped (links stay).
  const styleOf = (s) => (app.appearance.ircFormatting ? segmentStyle(s) : '');

  function open(e, url) {
    e.preventDefault();
    openUrl(url).catch((err) => console.error('could not open link', err));
  }
</script>

{#each segments as s, i (i)}{#if s.link}<a href={s.link} style={styleOf(s)} onclick={(e) => open(e, s.link)} title={s.link}>{s.text}</a>{:else if styleOf(s)}<span style={styleOf(s)}>{s.text}</span>{:else}{s.text}{/if}{/each}

<style>
  a {
    color: var(--link);
    text-decoration: none;
  }
  a:hover {
    text-decoration: underline;
  }
</style>
