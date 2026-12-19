<script>
  // Settings, laid out like ircx-old: a panel floating over the client with no
  // dimmed backdrop (what's behind stays readable), a section list on the
  // left, and the chosen page beside it. Every control saves as it's used, so
  // "Done" just closes.
  import { tick } from 'svelte';
  import { app, closeSettings } from '../../state.svelte.js';
  import AppearancePage from './AppearancePage.svelte';
  import NetworksPage from './NetworksPage.svelte';
  import NotificationsPage from './NotificationsPage.svelte';
  import PluginsPage from './PluginsPage.svelte';

  const SECTIONS = [
    { id: 'notifications', name: 'Notifications', icon: 'bell' },
    { id: 'networks', name: 'Networks', icon: 'globe' },
    { id: 'appearance', name: 'Appearance', icon: 'palette' },
    { id: 'plugins', name: 'Plugins', icon: 'puzzle' },
  ];

  let panel = $state();

  $effect(() => {
    tick().then(() => panel?.focus());
  });

  /** Where Escape would throw away typing: text fields, not checkboxes or menus. */
  const isTextEntry = (el) =>
    el instanceof HTMLElement &&
    (el.isContentEditable ||
      el.tagName === 'TEXTAREA' ||
      (el.tagName === 'INPUT' && !/^(checkbox|radio|button|submit|reset|range|color|file)$/.test(el.type)));

  function onkeydown(e) {
    if (e.key !== 'Escape') return;
    // Escape inside a field abandons what's being typed, not the window; on a
    // network's form it goes back to the list.
    if (app.setup) {
      e.stopPropagation();
      app.setup = null;
      return;
    }
    if (isTextEntry(e.target)) return;
    e.stopPropagation();
    closeSettings();
  }

  function choose(id) {
    app.settings = id;
    app.setup = null;
  }
</script>

<!-- On the window, so Escape works wherever focus is (it can land on the page
     body after a click replaces the focused button). -->
<svelte:window {onkeydown} />

<div class="backdrop" role="presentation" onmousedown={closeSettings}>
  <div
    class="panel"
    role="dialog"
    aria-modal="true"
    aria-label="Settings"
    tabindex="-1"
    bind:this={panel}
    onmousedown={(e) => e.stopPropagation()}
  >
    <div class="sections">
      <h1>Settings</h1>
      <div role="tablist" aria-orientation="vertical">
        {#each SECTIONS as s (s.id)}
          <button
            type="button"
            role="tab"
            id="settings-tab-{s.id}"
            aria-selected={app.settings === s.id}
            aria-controls="settings-panel-{s.id}"
            class:chosen={app.settings === s.id}
            onclick={() => choose(s.id)}
          >
            <svg viewBox="0 0 24 24" width="15" height="15" aria-hidden="true">
              {#if s.icon === 'bell'}
                <path d="M6 8a6 6 0 0 1 12 0c0 7 3 9 3 9H3s3-2 3-9M10.3 21a1.94 1.94 0 0 0 3.4 0" />
              {:else if s.icon === 'puzzle'}
                <path d="M19.4 13a1.6 1.6 0 0 0 0-2H18V7a1 1 0 0 0-1-1h-4V4.6a1.6 1.6 0 0 0-2 0V6H7a1 1 0 0 0-1 1v4H4.6a1.6 1.6 0 0 0 0 2H6v4a1 1 0 0 0 1 1h4v-1.4a1.6 1.6 0 0 1 2 0V18h4a1 1 0 0 0 1-1v-4z" />
              {:else if s.icon === 'palette'}
                <circle cx="13.5" cy="6.5" r="1.5" /><circle cx="17.5" cy="10.5" r="1.5" /><circle cx="8.5" cy="7.5" r="1.5" /><circle cx="6.5" cy="12.5" r="1.5" /><path d="M12 2C6.5 2 2 6.5 2 12s4.5 10 10 10c.93 0 1.7-.75 1.7-1.69 0-.44-.18-.84-.44-1.13-.29-.29-.44-.65-.44-1.13a1.64 1.64 0 0 1 1.67-1.67h2c3.05 0 5.55-2.5 5.55-5.55C22 6.01 17.46 2 12 2z" />
              {:else}
                <circle cx="12" cy="12" r="10" /><path d="M2 12h20M12 2a15.3 15.3 0 0 1 4 10 15.3 15.3 0 0 1-4 10 15.3 15.3 0 0 1-4-10 15.3 15.3 0 0 1 4-10z" />
              {/if}
            </svg>
            {s.name}
          </button>
        {/each}
      </div>
    </div>

    <div class="page-area" role="tabpanel" id="settings-panel-{app.settings}" aria-labelledby="settings-tab-{app.settings}" tabindex="-1">
      {#if app.settings === 'notifications'}
        <NotificationsPage ondone={closeSettings} />
      {:else if app.settings === 'networks'}
        <NetworksPage ondone={closeSettings} />
      {:else if app.settings === 'appearance'}
        <AppearancePage ondone={closeSettings} />
      {:else if app.settings === 'plugins'}
        <PluginsPage ondone={closeSettings} />
      {/if}
    </div>
  </div>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    z-index: 50;
    display: flex;
    align-items: center;
    justify-content: center;
  }
  .panel {
    display: grid;
    grid-template-columns: 196px minmax(0, 1fr);
    width: min(1240px, 94vw);
    height: min(760px, 88vh);
    overflow: hidden;
    border-radius: 10px;
    border: 1px solid var(--border-strong);
    background: var(--bg-overlay);
    box-shadow: var(--shadow-overlay);
    outline: none;
  }
  .sections {
    display: flex;
    flex-direction: column;
    gap: 16px;
    min-height: 0;
    padding: 20px 12px;
    border-right: 1px solid var(--border);
    background: var(--bg-sidebar);
  }
  h1 {
    margin: 0;
    padding: 0 8px;
    font-size: 15px;
    font-weight: 600;
  }
  [role='tablist'] {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  [role='tab'] {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 8px;
    border: 0;
    border-radius: var(--radius);
    background: none;
    color: var(--fg-muted);
    font-size: 13px;
    text-align: left;
    cursor: pointer;
  }
  [role='tab']:hover {
    background: var(--bg-hover);
    color: var(--fg);
  }
  [role='tab'].chosen {
    background: var(--bg-hover);
    color: var(--accent-text);
  }
  svg {
    fill: none;
    stroke: currentColor;
    stroke-width: 2;
    stroke-linecap: round;
    stroke-linejoin: round;
    flex-shrink: 0;
  }
  .page-area {
    min-width: 0;
    overflow-y: auto;
    outline: none;
  }
</style>
