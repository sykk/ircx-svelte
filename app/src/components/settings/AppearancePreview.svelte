<script>
  // A short sample conversation, drawn the way the message list draws one,
  // so every Appearance control shows what it does as it's used.
  import { formatTime } from '../../lib/theme.js';
  import { app, nickTint } from '../../state.svelte.js';
  import RichText from '../RichText.svelte';

  const at = (h, m) => new Date().setHours(h, m, 7, 0);
  const LINES = [
    { time: at(9, 41), nick: 'alex', text: 'morning! has anyone tried the new build yet?' },
    { time: at(9, 42), nick: 'mira', text: 'yes, the \x02themes\x02 are great. \x0304red\x03, \x0312blue\x03 and \x1ditalics\x1d all work' },
    { time: at(9, 42), nick: 'alex', kind: 'action', text: 'opens Appearance' },
    { time: at(9, 43), nick: 'sam', text: 'you: notes are at https://example.org/notes', highlight: true },
    { time: at(9, 44), nick: 'you', text: 'thanks, reading them now', own: true },
  ];
</script>

<div class="preview" aria-label="Preview">
  <div class="title"># ircx <span>A sample conversation</span></div>
  <div class="lines">
    <div class="day"><span>Today</span></div>
    {#each LINES as line, i (i)}
      <div class="line" class:highlight={line.highlight}>
        {#if app.appearance.timestamps !== 'off'}<time>{formatTime(line.time, app.appearance)}</time>{/if}
        {#if line.kind === 'action'}
          <span class="text">* <span class="nick" style:color={nickTint(line.nick)}>{line.nick}</span> <RichText text={line.text} /></span>
        {:else}
          <span class="nick" style:color={nickTint(line.nick)}>{line.nick}</span>
          <span class="text"><RichText text={line.text} /></span>
        {/if}
      </div>
    {/each}
  </div>
  <div class="input">Message #ircx</div>
</div>

<style>
  .preview {
    display: flex;
    flex-direction: column;
    overflow: hidden;
    border: 1px solid var(--border-strong);
    border-radius: 8px;
    background: var(--bg);
    color: var(--fg);
  }
  .title {
    padding: 10px 16px;
    border-bottom: 1px solid var(--border);
    font-weight: 600;
  }
  .title span {
    margin-left: 6px;
    font-weight: 400;
    font-size: 12px;
    color: var(--fg-faint);
  }
  .lines {
    padding: 8px 0;
    font-size: var(--text-size);
  }
  .day {
    display: flex;
    align-items: center;
    gap: 10px;
    margin: 4px 16px;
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
    padding: var(--line-pad) 16px;
    line-height: 1.45;
  }
  .line.highlight {
    background: var(--highlight-bg);
    box-shadow: inset 2px 0 var(--highlight);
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
  }
  .text {
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .input {
    margin: 4px 12px 12px;
    padding: 8px 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--bg-elevated);
    color: var(--fg-faint);
    font-size: 13px;
  }
</style>
