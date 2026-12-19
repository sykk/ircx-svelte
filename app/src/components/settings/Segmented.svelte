<script>
  // A row of mutually exclusive choices (radio buttons drawn as one control).
  let { label, options, value, onchange } = $props();
</script>

<div class="field">
  <span>{label}</span>
  <div class="segments" role="radiogroup" aria-label={label}>
    {#each options as o (o.value)}
      <button
        type="button"
        role="radio"
        aria-checked={value === o.value}
        class:chosen={value === o.value}
        onclick={() => value !== o.value && onchange(o.value)}>{o.label}</button
      >
    {/each}
  </div>
</div>

<style>
  .segments {
    display: grid;
    grid-auto-columns: 1fr;
    grid-auto-flow: column;
    overflow: hidden;
    border: 1px solid var(--border-strong);
    border-radius: 4px;
  }
  button {
    height: 30px;
    padding: 0 8px;
    border: 0;
    border-left: 1px solid var(--border-strong);
    background: none;
    color: var(--fg-muted);
    font-size: 12px;
    cursor: pointer;
  }
  button:first-child {
    border-left: 0;
  }
  button:hover {
    background: var(--bg-hover);
    color: var(--fg);
  }
  button.chosen {
    background: var(--bg-active);
    color: var(--fg);
    font-weight: 500;
  }
</style>
