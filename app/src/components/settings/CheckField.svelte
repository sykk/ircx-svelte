<script>
  // A checkbox with its label and, under it, what it does.
  let { label, hint = '', checked = $bindable(false), disabled = false, onchange } = $props();
  const id = `check-${Math.random().toString(36).slice(2)}`;
</script>

<div class="check" class:disabled>
  <input
    {id}
    type="checkbox"
    {disabled}
    bind:checked
    onchange={(e) => onchange?.(e.currentTarget.checked)}
  />
  <div class="text">
    <label for={id}>{label}</label>
    {#if hint}<span class="hint">{hint}</span>{/if}
  </div>
</div>

<style>
  .check {
    display: flex;
    gap: 8px;
  }
  .check.disabled {
    opacity: 0.5;
  }
  input {
    margin: 2px 0 0;
    width: 14px;
    height: 14px;
    flex-shrink: 0;
    accent-color: var(--accent);
  }
  .text {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }
  label {
    font-size: 13px;
  }
  .hint {
    font-size: 12px;
    color: var(--fg-faint);
  }
</style>
