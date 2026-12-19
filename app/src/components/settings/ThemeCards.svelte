<script>
  // One card per theme, each drawn in its own colours (as ircx-old's were):
  // two sample lines and a row of its main colours. Choosing one applies it.
  import { nickColor } from '../../lib/irc-format.js';
  import { BUILT_IN, schemeOf } from '../../lib/theme.js';

  let { themes, chosen, onchoose } = $props();

  const all = $derived([...BUILT_IN, ...themes]);
  const CHIPS = ['--bg', '--bg-elevated', '--border-strong', '--accent', '--ok', '--error'];

  const tokenStyle = (tokens = {}) =>
    Object.entries(tokens)
      .map(([k, v]) => `${k}:${v}`)
      .join(';');

  function detail(t) {
    if (t.appearance === 'system') return 'Follows your desktop';
    const kind = t.appearance === 'light' ? 'Light' : 'Dark';
    return t.builtIn ? `${kind}, built in` : `${kind}${t.author ? ` · by ${t.author}` : ''}`;
  }
</script>

<ul class="cards">
  {#each all as t (t.id)}
    <li>
      <button type="button" class="card" class:chosen={t.id === chosen} aria-pressed={t.id === chosen} onclick={() => onchoose(t.id)}>
        <span class="name">{t.name}</span>
        <span class="detail">{detail(t)}{t.id === chosen ? ' · in use' : ''}</span>
        <span class="sample" data-scheme={schemeOf(t)} style={tokenStyle(t.tokens)}>
          {#each ['alex', 'mira'] as nick (nick)}
            <span class="row"><span class="nick" style:color={nickColor(nick)}>{nick}</span> message</span>
          {/each}
          <span class="chips">
            {#each CHIPS as c (c)}<span class="chip" style:background="var({c})"></span>{/each}
          </span>
        </span>
      </button>
    </li>
  {/each}
</ul>

<style>
  .cards {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(140px, 1fr));
    gap: 10px;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .card {
    display: flex;
    flex-direction: column;
    gap: 2px;
    width: 100%;
    padding: 10px;
    border: 1px solid var(--border-strong);
    border-radius: 8px;
    background: none;
    color: var(--fg);
    text-align: left;
    cursor: pointer;
  }
  .card:hover {
    border-color: var(--fg-faint);
  }
  .card.chosen {
    border-color: var(--accent);
    box-shadow: 0 0 0 1px var(--accent);
  }
  .name {
    font-size: 13px;
    font-weight: 500;
  }
  .detail {
    font-size: 11px;
    color: var(--fg-faint);
  }
  .sample {
    display: flex;
    flex-direction: column;
    gap: 4px;
    margin-top: 6px;
    padding: 8px;
    border: 1px solid var(--border);
    border-radius: 6px;
    background: var(--bg);
    color: var(--fg);
    font-size: 11px;
  }
  .nick {
    font-weight: 600;
  }
  .chips {
    display: flex;
    gap: 3px;
    padding-top: 2px;
  }
  .chip {
    width: 12px;
    height: 12px;
    border-radius: 3px;
    border: 1px solid var(--border);
  }
</style>
