<script>
  import { openUrl } from '@tauri-apps/plugin-opener';
  import { parseIrc, segmentStyle } from '../lib/irc-format.js';

  let { text } = $props();
  const segments = $derived(parseIrc(text));

  function open(e, url) {
    e.preventDefault();
    openUrl(url).catch((err) => console.error('could not open link', err));
  }
</script>

{#each segments as s, i (i)}{#if s.link}<a href={s.link} style={segmentStyle(s)} onclick={(e) => open(e, s.link)} title={s.link}>{s.text}</a>{:else if segmentStyle(s)}<span style={segmentStyle(s)}>{s.text}</span>{:else}{s.text}{/if}{/each}

<style>
  a {
    color: var(--link);
    text-decoration: none;
  }
  a:hover {
    text-decoration: underline;
  }
</style>
