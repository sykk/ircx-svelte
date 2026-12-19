<script>
  import { invoke } from '@tauri-apps/api/core';
  import { displayName } from '../../state.svelte.js';
  import CheckField from './CheckField.svelte';

  /**
   * account: the soju account to add a network to, or
   * network: one of its networks to change.
   */
  let { account = null, network = null, onback } = $props();

  // The form starts from what the bouncer last said; later changes don't reset it.
  // svelte-ignore state_referenced_locally
  const s = network?.info.settings;
  // svelte-ignore state_referenced_locally
  const attrs = s?.bouncer?.attrs ?? {};
  let form = $state({
    name: attrs.name ?? '',
    host: attrs.host ?? '',
    port: attrs.port ?? '',
    tls: attrs.tls ? attrs.tls === '1' : true,
    nickname: attrs.nickname ?? '',
    realname: attrs.realname ?? '',
    pass: '',
    autoconnect: s?.autoconnect ?? true,
  });
  let clearPass = $state(false);
  let error = $state('');
  let busy = $state(false);

  async function save(e) {
    e.preventDefault();
    error = '';
    busy = true;
    const payload = {
      name: form.name,
      host: form.host,
      port: form.port === '' || form.port == null ? null : Number(form.port),
      tls: form.tls,
      nickname: form.nickname || null,
      realname: form.realname || null,
      pass: clearPass ? '' : form.pass || null, // null = keep it
    };
    try {
      if (network) {
        await invoke('bouncer_update', { network: network.id, form: payload });
        if (form.autoconnect !== s.autoconnect) {
          await invoke('update_network', {
            network: network.id,
            form: { settings: { ...s, autoconnect: form.autoconnect }, saslPassword: null, serverPassword: null },
          });
        }
      } else {
        await invoke('bouncer_add', { account: account.id, form: payload });
      }
      onback();
    } catch (err) {
      error = String(err);
    } finally {
      busy = false;
    }
  }
</script>

<form class="page" onsubmit={save}>
  <header>
    <div class="titles">
      <button type="button" class="back" onclick={onback}>‹ Networks</button>
      <h2>{network ? 'Bouncer network' : `Add a network to ${displayName(account)}`}</h2>
      <div class="blurb">
        {#if network}
          These settings live on the bouncer, which stays connected for you. Changes apply there right away.
        {:else}
          The bouncer connects to it and stays connected; it appears here once the bouncer has added it.
          If the bouncer refuses, the reason shows in {displayName(account)}'s server messages.
        {/if}
      </div>
    </div>
    <div class="actions">
      <button type="button" class="btn secondary" onclick={onback}>Cancel</button>
      <button type="submit" class="btn primary" disabled={busy}>{network ? 'Save' : 'Add'}</button>
    </div>
  </header>

  {#if error}<p class="note error" role="alert">{error}</p>{/if}

  <section class="group">
    <h3>Server</h3>
    <label class="field"><span>Name</span><input bind:value={form.name} placeholder="Shown in the sidebar (optional)" /></label>
    <div class="row">
      <label class="field grow"><span>Address</span><input bind:value={form.host} required placeholder="irc.example.net" /></label>
      <label class="field port"><span>Port</span><input type="number" bind:value={form.port} min="1" max="65535" placeholder={form.tls ? '6697' : '6667'} /></label>
    </div>
    <CheckField label="Use TLS" hint="Between the bouncer and the server." bind:checked={form.tls} />
    <label class="field">
      <span>Server password <em>(rarely needed)</em></span>
      <input type="password" bind:value={form.pass} disabled={clearPass} placeholder={network ? 'Leave blank to keep' : ''} />
    </label>
    {#if network}
      <CheckField label="Remove the server password" bind:checked={clearPass} />
    {/if}
  </section>

  <section class="group">
    <h3>Identity</h3>
    <div class="row">
      <label class="field grow"><span>Nickname <em>(optional)</em></span><input bind:value={form.nickname} placeholder="The bouncer's default" /></label>
      <label class="field grow"><span>Real name <em>(optional)</em></span><input bind:value={form.realname} placeholder="The bouncer's default" /></label>
    </div>
  </section>

  {#if network}
    <section class="group">
      <h3>In ircx</h3>
      <CheckField label="Connect when ircx starts" bind:checked={form.autoconnect} />
    </section>
  {/if}
</form>

<style>
  .page {
    display: flex;
    flex-direction: column;
    gap: 24px;
    padding: 24px 32px;
    max-width: 760px;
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
  .back {
    align-self: flex-start;
    border: 0;
    background: none;
    padding: 0;
    color: var(--accent-text);
    font-size: 12px;
    cursor: pointer;
  }
  .back:hover {
    text-decoration: underline;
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
  .actions {
    display: flex;
    gap: 8px;
    flex-shrink: 0;
  }
  .row {
    display: flex;
    gap: 10px;
  }
  .grow {
    flex: 1;
  }
  .port {
    width: 100px;
  }
  em {
    font-style: normal;
    color: var(--fg-faint);
  }
</style>
