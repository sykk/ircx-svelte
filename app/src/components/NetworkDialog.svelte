<script>
  import { invoke } from '@tauri-apps/api/core';
  import { select, SERVER_BUFFER } from '../state.svelte.js';

  /** network: an existing network to edit, or null to add one. */
  let { network = null, onclose } = $props();

  const PRESETS = {
    libera: { name: 'Libera.Chat', host: 'irc.libera.chat', port: 6697, tls: true },
    oftc: { name: 'OFTC', host: 'irc.oftc.net', port: 6697, tls: true },
    ergo: { name: 'Local Ergo', host: '127.0.0.1', port: 6667, tls: false },
  };

  // The form starts from the saved settings once; later changes don't reset it.
  // svelte-ignore state_referenced_locally
  const s = network?.info.settings;
  let form = $state({
    name: s?.name ?? '',
    host: s?.host ?? '',
    port: s?.port ?? 6697,
    tls: s?.tls ?? true,
    tlsVerify: s?.tlsVerify ?? true,
    nick: s?.nick ?? '',
    username: s?.username ?? '',
    realname: s?.realname ?? '',
    saslUsername: s?.saslUsername ?? '',
    saslPassword: '',
    serverPassword: '',
    autoconnect: s?.autoconnect ?? true,
    channels: (s?.channels ?? []).join(' '),
  });
  let clearSasl = $state(false);
  let clearServer = $state(false);
  let error = $state('');
  let busy = $state(false);
  let confirmRemove = $state(false);

  function applyPreset(key) {
    const p = PRESETS[key];
    if (!p) return;
    Object.assign(form, p);
  }

  function password(value, clear) {
    if (clear) return '';
    return value ? value : null; // null = keep what's saved
  }

  async function save(e) {
    e.preventDefault();
    error = '';
    busy = true;
    const settings = {
      name: form.name,
      host: form.host,
      port: Number(form.port),
      tls: form.tls,
      tlsVerify: form.tlsVerify,
      nick: form.nick,
      username: form.username || null,
      realname: form.realname || null,
      saslUsername: form.saslUsername || null,
      autoconnect: form.autoconnect,
      channels: form.channels.split(/[\s,]+/).filter(Boolean),
    };
    const payload = {
      settings,
      saslPassword: password(form.saslPassword, clearSasl),
      serverPassword: password(form.serverPassword, clearServer),
    };
    try {
      if (network) {
        await invoke('update_network', { network: network.id, form: payload });
      } else {
        const info = await invoke('add_network', { form: payload });
        select(info.id, SERVER_BUFFER);
      }
      onclose();
    } catch (err) {
      error = String(err);
    } finally {
      busy = false;
    }
  }

  async function remove() {
    busy = true;
    try {
      await invoke('remove_network', { network: network.id });
      onclose();
    } catch (err) {
      error = String(err);
      busy = false;
    }
  }

  function onkeydown(e) {
    if (e.key === 'Escape') onclose();
  }
</script>

<svelte:window {onkeydown} />

<div class="modal-bg" role="presentation" onclick={(e) => e.target === e.currentTarget && onclose()}>
  <form class="modal" onsubmit={save}>
    <h2>{network ? 'Network settings' : 'Add a network'}</h2>

    {#if !network}
      <div class="presets">
        <span>Quick start:</span>
        {#each Object.entries(PRESETS) as [key, p] (key)}
          <button type="button" class="chip" onclick={() => applyPreset(key)}>{p.name}</button>
        {/each}
      </div>
    {/if}

    <label>Name <input bind:value={form.name} placeholder="Shown in the sidebar (optional)" /></label>
    <div class="row">
      <label class="grow">Server <input bind:value={form.host} required placeholder="irc.example.net" /></label>
      <label class="port">Port <input type="number" bind:value={form.port} min="1" max="65535" required /></label>
    </div>
    <div class="row checks">
      <label class="check"><input type="checkbox" bind:checked={form.tls} /> Use TLS</label>
      {#if form.tls}
        <label class="check" title="Only turn this off for servers with a self-signed certificate you trust">
          <input type="checkbox" bind:checked={form.tlsVerify} /> Verify certificate
        </label>
      {/if}
    </div>
    {#if form.tls && !form.tlsVerify}
      <p class="warn">Without verification, someone on the network path could read your traffic. Use this only for servers you trust.</p>
    {/if}

    <div class="row">
      <label class="grow">Nickname <input bind:value={form.nick} required /></label>
      <label class="grow">Username <input bind:value={form.username} placeholder="Same as nickname" /></label>
    </div>
    <label>Real name <input bind:value={form.realname} placeholder="Same as nickname" /></label>
    <label>Channels to join <input bind:value={form.channels} placeholder="#one #two" /></label>

    <fieldset>
      <legend>Account login (SASL)</legend>
      <div class="row">
        <label class="grow">Account <input bind:value={form.saslUsername} autocomplete="username" /></label>
        <label class="grow">
          Password
          <input
            type="password"
            bind:value={form.saslPassword}
            autocomplete="current-password"
            disabled={clearSasl}
            placeholder={network?.info.hasSaslPassword ? 'Saved; leave blank to keep' : ''}
          />
        </label>
      </div>
      {#if network?.info.hasSaslPassword}
        <label class="check small"><input type="checkbox" bind:checked={clearSasl} /> Remove saved password</label>
      {/if}
    </fieldset>

    <details>
      <summary>More options</summary>
      <label>
        Server password
        <input
          type="password"
          bind:value={form.serverPassword}
          disabled={clearServer}
          placeholder={network?.info.hasServerPassword ? 'Saved; leave blank to keep' : 'Rarely needed'}
        />
      </label>
      {#if network?.info.hasServerPassword}
        <label class="check small"><input type="checkbox" bind:checked={clearServer} /> Remove saved server password</label>
      {/if}
      <label class="check"><input type="checkbox" bind:checked={form.autoconnect} /> Connect when the app starts</label>
    </details>

    <p class="hint">Passwords are kept in your system keyring, not in the app's database.</p>
    {#if network}<p class="hint">Connection changes apply the next time you connect.</p>{/if}
    {#if error}<p class="error">{error}</p>{/if}

    <div class="actions">
      {#if network}
        {#if confirmRemove}
          <span class="confirm">Delete this network and its history?</span>
          <button type="button" class="danger" onclick={remove} disabled={busy}>Delete</button>
          <button type="button" onclick={() => (confirmRemove = false)}>Keep</button>
        {:else}
          <button type="button" class="danger-outline" onclick={() => (confirmRemove = true)}>Remove network</button>
        {/if}
      {/if}
      <span class="spacer"></span>
      <button type="button" onclick={onclose}>Cancel</button>
      <button class="primary" type="submit" disabled={busy}>{network ? 'Save' : 'Add and connect'}</button>
    </div>
  </form>
</div>

<style>
  .modal-bg {
    position: fixed;
    inset: 0;
    background: rgb(0 0 0 / 0.5);
    display: grid;
    place-items: center;
    z-index: 10;
  }
  .modal {
    background: var(--bg);
    border: 1px solid var(--border);
    border-radius: 10px;
    padding: 20px 24px;
    width: min(520px, calc(100vw - 32px));
    max-height: calc(100vh - 32px);
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  h2 {
    margin: 0 0 4px;
    font-size: 18px;
  }
  label {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 13px;
    color: var(--fg-muted);
  }
  label.check {
    flex-direction: row;
    align-items: center;
    gap: 8px;
  }
  .small {
    font-size: 12px;
  }
  input:not([type='checkbox']) {
    background: var(--bg-elevated);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 7px 9px;
    color: var(--fg);
  }
  input:disabled {
    opacity: 0.5;
  }
  .row {
    display: flex;
    gap: 10px;
  }
  .checks {
    gap: 20px;
  }
  .grow {
    flex: 1;
  }
  .port {
    width: 90px;
  }
  .presets {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 13px;
    color: var(--fg-muted);
    flex-wrap: wrap;
  }
  .chip {
    border: 1px solid var(--border);
    background: var(--bg-elevated);
    border-radius: 99px;
    padding: 3px 10px;
    cursor: pointer;
    font-size: 12px;
  }
  .chip:hover {
    border-color: var(--accent);
  }
  fieldset {
    border: 1px solid var(--border);
    border-radius: var(--radius);
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding: 10px 12px 12px;
    margin: 0;
  }
  legend {
    font-size: 12px;
    color: var(--fg-muted);
    padding: 0 4px;
  }
  details {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  details[open] {
    display: flex;
  }
  details > :not(summary) {
    margin-top: 10px;
  }
  summary {
    cursor: pointer;
    font-size: 13px;
    color: var(--fg-muted);
  }
  .hint {
    margin: 0;
    font-size: 12px;
    color: var(--fg-faint);
  }
  .warn {
    margin: 0;
    font-size: 12px;
    color: var(--warn);
  }
  .error {
    color: var(--error);
    margin: 0;
  }
  .actions {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .spacer {
    flex: 1;
  }
  .confirm {
    font-size: 13px;
    color: var(--error);
  }
  .actions button {
    border: 1px solid var(--border);
    background: var(--bg-elevated);
    border-radius: var(--radius);
    padding: 7px 14px;
    cursor: pointer;
  }
  .actions .primary {
    background: var(--accent);
    border-color: var(--accent);
    color: white;
  }
  .actions .danger {
    background: var(--error);
    border-color: var(--error);
    color: white;
  }
  .actions .danger-outline {
    color: var(--error);
  }
  button:disabled {
    opacity: 0.6;
    cursor: default;
  }
</style>
