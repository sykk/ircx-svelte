<script>
  import { invoke } from '@tauri-apps/api/core';
  import { prettyFingerprint, select, SERVER_BUFFER } from '../../state.svelte.js';
  import CheckField from './CheckField.svelte';

  /** network: an existing network to edit, or null to add one. */
  let { network = null, onback } = $props();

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
    tlsPin: s?.tlsPin ?? null,
    clientCert: s?.clientCert ?? '',
    nick: s?.nick ?? '',
    username: s?.username ?? '',
    realname: s?.realname ?? '',
    saslUsername: s?.saslUsername ?? '',
    saslPassword: '',
    serverPassword: '',
    autoconnect: s?.autoconnect ?? true,
    channels: (s?.channels ?? []).join(' '),
    awayMessage: s?.awayMessage ?? '',
  });
  let clearSasl = $state(false);
  let clearServer = $state(false);
  let error = $state('');
  let busy = $state(false);

  // The usual IRC ports: turning TLS on or off moves between them, and
  // leaves any other port alone.
  const PLAIN_PORT = 6667;
  const TLS_PORT = 6697;
  function tlsChanged(on) {
    const port = Number(form.port);
    if (on && port === PLAIN_PORT) form.port = TLS_PORT;
    else if (!on && port === TLS_PORT) form.port = PLAIN_PORT;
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
      ...(s ?? {}), // keeps fields this form doesn't show (watched nicks)
      name: form.name,
      host: form.host,
      port: Number(form.port),
      tls: form.tls,
      tlsVerify: form.tlsVerify,
      tlsPin: form.tlsPin,
      clientCert: form.clientCert || null,
      nick: form.nick,
      username: form.username || null,
      realname: form.realname || null,
      saslUsername: form.saslUsername || null,
      autoconnect: form.autoconnect,
      channels: form.channels.split(/[\s,]+/).filter(Boolean),
      awayMessage: form.awayMessage || null,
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
      <h2>{network ? 'Network settings' : 'Add a network'}</h2>
      <div class="blurb">
        Passwords are kept in your system keyring, not in ircx's database.
        {#if network}Connection changes apply the next time you connect.{/if}
      </div>
    </div>
    <div class="actions">
      <button type="button" class="btn secondary" onclick={onback}>Cancel</button>
      <button type="submit" class="btn primary" disabled={busy}>{network ? 'Save' : 'Add and connect'}</button>
    </div>
  </header>

  {#if error}<p class="note error" role="alert">{error}</p>{/if}

  {#if !network}
    <section class="group">
      <h3>Start from</h3>
      <div class="presets">
        {#each Object.entries(PRESETS) as [key, p] (key)}
          <button type="button" class="btn secondary" onclick={() => Object.assign(form, p)}>{p.name}</button>
        {/each}
      </div>
    </section>
  {/if}

  <section class="group">
    <h3>Server</h3>
    <label class="field"><span>Name</span><input bind:value={form.name} placeholder="Shown in the sidebar (optional)" /></label>
    <div class="row">
      <label class="field grow"><span>Address</span><input bind:value={form.host} required placeholder="irc.example.net" /></label>
      <label class="field port"><span>Port</span><input type="number" bind:value={form.port} min="1" max="65535" required /></label>
    </div>
    <CheckField label="Use TLS" hint="Encrypts the connection. Almost every network supports it on port 6697." bind:checked={form.tls} onchange={tlsChanged} />
    {#if form.tls && Number(form.port) === PLAIN_PORT}
      <p class="note warn">Port {PLAIN_PORT} is almost always plain text, so TLS won't connect there. Networks usually take TLS on {TLS_PORT}.</p>
    {/if}
    <CheckField label="Connect when ircx starts" bind:checked={form.autoconnect} />
  </section>

  <section class="group">
    <h3>Identity</h3>
    <div class="row">
      <label class="field grow"><span>Nickname</span><input bind:value={form.nick} required /></label>
      <label class="field grow"><span>Username <em>(optional)</em></span><input bind:value={form.username} placeholder="Same as nickname" /></label>
    </div>
    <label class="field"><span>Real name <em>(optional)</em></span><input bind:value={form.realname} placeholder="Same as nickname" /></label>
    <label class="field"><span>Channels to join</span><input bind:value={form.channels} placeholder="#one #two" /></label>
    <p class="note">Channels you join or leave are added to or removed from this list automatically.</p>
    <label class="field"><span>Away message <em>(optional)</em></span><input bind:value={form.awayMessage} placeholder="Away from the keyboard" /></label>
    <p class="note">What this network is told when you go away after being idle (Settings → Notifications).</p>
  </section>

  <section class="group">
    <h3>Account login (SASL)</h3>
    <div class="row">
      <label class="field grow"><span>Account</span><input bind:value={form.saslUsername} autocomplete="username" /></label>
      <label class="field grow">
        <span>Password</span>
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
      <CheckField label="Remove the saved password" bind:checked={clearSasl} />
    {/if}
    <p class="note">
      ircx uses SCRAM-SHA-256 when the server offers it, so your password never crosses the
      network, and PLAIN otherwise.
    </p>
  </section>

  {#if form.tls}
    <section class="group">
      <h3>Certificates</h3>
      {#if form.tlsPin}
        <div class="pinned">
          <div>
            <div class="label">Trusted certificate</div>
            <code>{prettyFingerprint(form.tlsPin)}</code>
          </div>
          <button type="button" class="btn secondary" onclick={() => (form.tlsPin = null)}>Forget</button>
        </div>
        <p class="note">
          This server's certificate didn't pass normal checks, and you chose to trust this exact one.
          If it changes, ircx will ask again.
        </p>
      {/if}
      <CheckField
        label="Skip certificate checks"
        hint="Accepts any certificate. Prefer trusting the specific certificate when ircx asks."
        checked={!form.tlsVerify}
        onchange={(skip) => (form.tlsVerify = !skip)}
      />
      {#if !form.tlsVerify}
        <p class="note warn">Without checks, someone on the network path could read your traffic.</p>
      {/if}
      <label class="field">
        <span>Client certificate <em>(optional)</em></span>
        <input bind:value={form.clientCert} placeholder="/path/to/ircx.pem" spellcheck="false" />
      </label>
      <p class="note">
        A PEM file with your certificate and private key. Networks that support CertFP log you in
        with it (SASL EXTERNAL), no password needed. Make one with:
        <code>openssl req -x509 -new -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 1825 -subj /CN=ircx -keyout ircx.pem -out ircx.pem</code>
      </p>
    </section>
  {/if}

  <section class="group">
    <h3>Advanced</h3>
    <label class="field">
      <span>Server password <em>(rarely needed)</em></span>
      <input
        type="password"
        bind:value={form.serverPassword}
        disabled={clearServer}
        placeholder={network?.info.hasServerPassword ? 'Saved; leave blank to keep' : ''}
      />
    </label>
    {#if network?.info.hasServerPassword}
      <CheckField label="Remove the saved server password" bind:checked={clearServer} />
    {/if}
  </section>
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
  .presets {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
  }
  .pinned {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 10px 12px;
    border-radius: var(--radius);
    background: var(--bg-elevated);
  }
  .label {
    font-size: 12px;
    color: var(--fg-muted);
    margin-bottom: 4px;
  }
  code {
    font-family: var(--font-mono);
    font-size: 11px;
    overflow-wrap: anywhere;
  }
  .note code {
    display: block;
    margin-top: 6px;
    padding: 6px 8px;
    border-radius: 4px;
    background: var(--bg-elevated);
    user-select: all;
  }
  em {
    font-style: normal;
    color: var(--fg-faint);
  }
</style>
