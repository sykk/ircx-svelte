<script>
  // The heading every section sits under, and the way out. Nothing here
  // commits: controls save as they're used, so Done only closes.
  let { title, blurb = '', ondone, busy = false, children } = $props();
</script>

<div class="page">
  <header>
    <div class="titles">
      <h2>{title}</h2>
      {#if blurb}<div class="blurb">{blurb}</div>{/if}
    </div>
    <button type="button" class="btn secondary" disabled={busy} onclick={ondone}>Done</button>
  </header>
  {@render children()}
</div>

<style>
  .page {
    display: flex;
    flex-direction: column;
    gap: 24px;
    padding: 24px 32px;
  }
  header {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 24px;
  }
  .titles {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  h2 {
    margin: 0;
    font-size: 22px;
    font-weight: 600;
  }
  .blurb {
    font-size: 12px;
    color: var(--fg-faint);
  }
</style>
