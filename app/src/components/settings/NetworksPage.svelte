<script>
  import { invoke } from '@tauri-apps/api/core';
  import { app, bouncerAccount, displayName, networkList } from '../../state.svelte.js';
  import BouncerNetworkForm from './BouncerNetworkForm.svelte';
  import NetworkForm from './NetworkForm.svelte';
  import SettingsPage from './SettingsPage.svelte';

  let { ondone } = $props();

  let confirming = $state(null);
  let error = $state('');

  function statusLabel(n) {
    const s = n.status;
    if (s.state === 'connected') return 'Connected';
    if (s.state === 'connecting') return 'Connecting…';
    if (s.state === 'reconnecting') return `Reconnecting in ${Math.max(1, Math.round(s.delayMs / 1000))}s`;
    return 'Disconnected';
  }

  /** What the bouncer says about its connection to the server. */
  function upstreamLabel(n) {
    const state = n.info.settings.bouncer.attrs.state;
    if (bouncerAccount(n)?.status.state !== 'connected' || !state) return null;
    return `Bouncer ${state === 'connected' ? 'connected' : state === 'connecting' ? 'connecting…' : 'disconnected'}`;
  }

  function childCount(n) {
    return networkList().filter((c) => c.info.settings.bouncer?.account === n.id).length;
  }

  async function toggle(n) {
    error = '';
    const running = n.status.state !== 'disconnected';
    try {
      await invoke(running ? 'disconnect_network' : 'connect_network', { network: n.id });
    } catch (e) {
      error = `${displayName(n)} couldn't be ${running ? 'stopped' : 'started'}: ${e}`;
    }
  }

  async function remove(n) {
    error = '';
    confirming = null;
    try {
      await invoke('remove_network', { network: n.id });
    } catch (e) {
      error = `${displayName(n)} couldn't be removed: ${e}`;
    }
  }
</script>

{#if app.setup?.bouncerAccount != null && app.networks[app.setup.bouncerAccount]}
  <BouncerNetworkForm account={app.networks[app.setup.bouncerAccount]} onback={() => (app.setup = null)} />
{:else if app.setup?.network != null && app.networks[app.setup.network]?.info.settings.bouncer}
  {#key app.setup.network}
    <BouncerNetworkForm network={app.networks[app.setup.network]} onback={() => (app.setup = null)} />
  {/key}
{:else if app.setup}
  {#key app.setup.network}
    <NetworkForm
      network={app.setup.network == null ? null : app.networks[app.setup.network]}
      onback={() => (app.setup = null)}
    />
  {/key}
{:else}
  <SettingsPage
    title="Networks"
    blurb="The servers ircx connects to. Removing one disconnects it and forgets its settings and history."
    {ondone}
  >
    <div class="list-wrap">
      <div><button type="button" class="btn primary" onclick={() => (app.setup = { network: null })}>Add a network</button></div>
      {#if error}<p class="note error" role="alert">{error}</p>{/if}

      {#if networkList().length === 0}
        <p class="note">Nothing configured. A network is a server address and a nickname.</p>
      {:else}
        <ul>
          {#each networkList() as n (n.id)}
            {@const s = n.info.settings}
            {@const link = s.bouncer}
            <li class:child={link}>
              <div class="info">
                <h3>
                  <span class="dot {n.status.state}" aria-hidden="true"></span>
                  {displayName(n)}
                  <span class="state">{statusLabel(n)}</span>
                </h3>
                {#if link}
                  <p class="mono">
                    {link.attrs.host ?? '?'}{link.attrs.port ? `:${link.attrs.port}` : ''} · {link.attrs.tls === '0' ? 'no TLS' : 'TLS'}{n.nick ? ` · ${n.nick}` : ''}
                    · via {bouncerAccount(n) ? displayName(bouncerAccount(n)) : 'bouncer'}{upstreamLabel(n) ? ` · ${upstreamLabel(n)}` : ''}
                  </p>
                  {#if link.attrs.error}<p class="failed">Bouncer: {link.attrs.error}</p>{/if}
                {:else}
                  <p class="mono">
                    {s.host}:{s.port} · {s.tls ? 'TLS' : 'no TLS'}{n.nick ? ` · ${n.nick}` : ''}{n.bouncer ? ' · bouncer account' : ''}
                  </p>
                {/if}
                {#if n.status.state === 'disconnected' && n.status.error}
                  <p class="failed">{n.status.error}</p>
                {/if}
                {#if confirming === n.id}
                  <p class="confirm">
                    {#if link}
                      Deletes it from the bouncer too, which disconnects it there. Its history in ircx goes with it.
                    {:else if childCount(n)}
                      Also removes its {childCount(n)} bouncer {childCount(n) === 1 ? 'network' : 'networks'} from ircx. They stay on the bouncer.
                    {/if}
                  </p>
                {/if}
              </div>
              <div class="actions">
                {#if confirming === n.id}
                  <button type="button" class="btn danger" aria-label="{link ? 'Delete' : 'Remove'} {displayName(n)}" onclick={() => remove(n)}>{link ? 'Delete' : 'Remove'}</button>
                  <button type="button" class="btn secondary" aria-label="Keep {displayName(n)}" onclick={() => (confirming = null)}>Keep</button>
                {:else}
                  {#if n.bouncer}
                    <button type="button" class="btn secondary" aria-label="Add a network to {displayName(n)}" onclick={() => (app.setup = { bouncerAccount: n.id })}>Add network</button>
                  {/if}
                  <button type="button" class="btn secondary" onclick={() => toggle(n)}>
                    {n.status.state === 'disconnected' ? 'Connect' : 'Disconnect'}
                  </button>
                  <button type="button" class="btn secondary" aria-label="Settings for {displayName(n)}" onclick={() => (app.setup = { network: n.id })}>Settings</button>
                  <button type="button" class="btn secondary" aria-label="{link ? 'Delete' : 'Remove'} {displayName(n)}" onclick={() => (confirming = n.id)}>{link ? 'Delete' : 'Remove'}</button>
                {/if}
              </div>
            </li>
          {/each}
        </ul>
      {/if}
    </div>
  </SettingsPage>
{/if}

<style>
  .list-wrap {
    display: flex;
    flex-direction: column;
    gap: 16px;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  li {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 16px;
    padding: 12px 0;
  }
  li + li {
    border-top: 1px solid var(--border);
  }
  li.child {
    padding-left: 20px;
  }
  .confirm:empty {
    display: none;
  }
  .confirm {
    margin: 4px 0 0;
    font-size: 11px;
    color: var(--warn);
  }
  .info {
    display: flex;
    flex-direction: column;
    gap: 4px;
    min-width: 0;
  }
  h3 {
    display: flex;
    align-items: center;
    gap: 8px;
    margin: 0;
    font-size: 13px;
    font-weight: 500;
  }
  .state {
    font-size: 11px;
    font-weight: 400;
    color: var(--fg-faint);
  }
  .mono {
    margin: 0;
    font-family: var(--font-mono);
    font-size: 11px;
    color: var(--fg-faint);
  }
  .failed {
    margin: 0;
    font-size: 11px;
    color: var(--error);
  }
  .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    flex-shrink: 0;
    background: var(--fg-faint);
  }
  .dot.connected {
    background: var(--ok);
  }
  .dot.connecting,
  .dot.reconnecting {
    background: var(--warn);
  }
  .actions {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-shrink: 0;
  }
</style>
