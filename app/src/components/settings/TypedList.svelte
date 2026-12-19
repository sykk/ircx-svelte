<script>
  // A titled list of words with a field to add more (highlight words, hushed nicks).
  let { title, label, addLabel, placeholder = '', items, empty, note = '', onchange } = $props();

  let typed = $state('');
  const entry = $derived(typed.trim());
  const duplicate = $derived(items.some((i) => i.toLowerCase() === entry.toLowerCase()));

  function add(e) {
    e.preventDefault();
    if (!entry || duplicate) return;
    onchange([...items, entry]);
    typed = '';
  }
</script>

<section class="group">
  <h3>{title}</h3>
  <form class="add" onsubmit={add}>
    <label class="field grow">
      <span>{label}</span>
      <input bind:value={typed} {placeholder} />
    </label>
    <button class="btn primary" type="submit" aria-label={addLabel} disabled={!entry || duplicate}>Add</button>
  </form>
  {#if items.length === 0}
    <p class="note">{empty}</p>
  {:else}
    <ul>
      {#each items as item, i (item)}
        <li>
          <span>{item}</span>
          <button type="button" class="remove" aria-label="Remove {item}" onclick={() => onchange(items.filter((_, j) => j !== i))}>Remove</button>
        </li>
      {/each}
    </ul>
  {/if}
  {#if note}<p class="note">{note}</p>{/if}
</section>

<style>
  .add {
    display: flex;
    align-items: flex-end;
    gap: 8px;
  }
  .grow {
    flex: 1;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  li {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 6px 10px;
    border-radius: var(--radius);
    background: var(--bg-elevated);
    font-size: 13px;
  }
  .remove {
    border: 0;
    background: none;
    color: var(--fg-faint);
    font-size: 12px;
    cursor: pointer;
  }
  .remove:hover {
    color: var(--error);
  }
</style>
