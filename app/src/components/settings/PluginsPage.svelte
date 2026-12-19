<script>
  // Laid out like ircx-old's Plugins page: install from a folder, then one
  // row per plugin with Permissions and Remove. Permissions opens what the
  // plugin asks to do, and is where it's turned on (granting exactly that)
  // or off. Installing grants nothing: plugins start turned off.
  import { invoke } from '@tauri-apps/api/core';
  import { open } from '@tauri-apps/plugin-dialog';
  import { fold } from '../../lib/irc-format.js';
  import { app, displayName, networkList, reloadPlugins, SERVER_BUFFER, sortedBuffers } from '../../state.svelte.js';
  import Segmented from './Segmented.svelte';
  import SettingsPage from './SettingsPage.svelte';

  let { ondone } = $props();

  /** What each permission lets a plugin do (chat_plugins::Permission). */
  const PERMISSIONS = {
    'messages:read': 'Read messages where it can act',
    'messages:send': 'Send messages and notices as you',
    'messages:transform': 'Change or stop messages you send',
    'irc:raw': 'Send any IRC command as you (kick, ban, change modes…)',
    storage: 'Keep its own data on this computer',
  };
  const SHORT = {
    'messages:read': 'read messages',
    'messages:send': 'send messages',
    'messages:transform': 'change what you send',
    'irc:raw': 'send any IRC command',
    storage: 'keep data',
  };

  let editing = $state(null);
  let confirming = $state(null);
  let busy = $state(false);
  let error = $state('');

  const plugin = $derived(app.plugins.find((p) => p.id === editing) ?? null);

  async function run(what, f) {
    error = '';
    busy = true;
    try {
      return await f();
    } catch (e) {
      error = `${what}: ${e}`;
    } finally {
      busy = false;
      await reloadPlugins();
    }
  }

  async function install() {
    error = '';
    let source;
    try {
      source = await open({ directory: true, title: 'Choose a plugin folder' });
    } catch (e) {
      error = `Couldn't open the folder picker: ${e}`;
      return;
    }
    if (!source) return;
    const info = await run("Couldn't install it", () => invoke('install_plugin', { source }));
    // Choosing what it may do is why it was installed.
    if (info) editing = info.id;
  }

  const setOn = (id, on) =>
    run(on ? "Couldn't turn it on" : "Couldn't turn it off", () => invoke('set_plugin', { id, on }));

  const remove = (id) => run("Couldn't remove it", () => invoke('remove_plugin', { id }));

  // ---- where it can act (chat_plugins::Scope) ----
  const WHOLE = '';
  const places = (p) => (p.scope?.kind === 'only' ? p.scope.places : []);
  const setScope = (id, scope) => run("Couldn't change where it can act", () => invoke('set_plugin_scope', { id, scope }));

  let addNetwork = $state(null);
  let addBuffer = $state(WHOLE);
  const addNet = $derived(app.networks[addNetwork] ?? networkList()[0] ?? null);
  const addChoices = $derived(addNet ? sortedBuffers(addNet).filter((b) => b.name !== SERVER_BUFFER) : []);

  function placeName(pl) {
    const n = app.networks[pl.network];
    const net = n ? displayName(n) : `network ${pl.network}`;
    return pl.buffer == null ? { what: `Everything on ${net}`, where: '' } : { what: pl.buffer, where: net };
  }

  const covered = (p, network, buffer) =>
    places(p).some((pl) => pl.network === network && (pl.buffer == null || (buffer !== WHOLE && fold(pl.buffer) === fold(buffer))));

  function addPlace(p) {
    if (!addNet) return;
    const place = { network: addNet.id, buffer: addBuffer === WHOLE ? null : addBuffer };
    setScope(p.id, { kind: 'only', places: [...places(p), place] });
    addBuffer = WHOLE;
  }

  const removePlace = (p, i) =>
    setScope(p.id, { kind: 'only', places: places(p).filter((_, j) => j !== i) });

  function scopeText(p) {
    if (p.scope?.kind !== 'only') return '';
    const list = places(p).map((pl) => placeName(pl).what);
    if (!list.length) return ' · allowed nowhere';
    return ` · only ${list.length > 2 ? `${list.slice(0, 2).join(', ')} and ${list.length - 2} more` : list.join(' and ')}`;
  }

  const openFolder = () => run("Couldn't open the plugins folder", () => invoke('open_plugins_folder'));

  const asks = (p) => p.manifest?.permissions ?? [];

  function summary(p) {
    const list = (perms) => perms.map((x) => SHORT[x] ?? x).join(', ');
    switch (p.status) {
      case 'on':
        return { text: (p.granted.length ? `On · allowed to ${list(p.granted)}` : 'On · no permissions') + scopeText(p), tone: '' };
      case 'needsApproval':
        return { text: 'Off · this version asks for more permissions', tone: 'warn' };
      case 'failed':
        return { text: p.problem ?? "Couldn't load it", tone: 'error' };
      default:
        return { text: asks(p).length ? `Off · asks to ${list(asks(p))}` : 'Off · asks for no permissions', tone: 'muted' };
    }
  }
</script>

{#if plugin}
  <SettingsPage title={plugin.manifest?.name ?? plugin.id} blurb="What this plugin is allowed to do." {busy} ondone={() => !busy && ondone()}>
    <section class="group">
      <h3>It asks to</h3>
      {#if asks(plugin).length}
        <ul class="perms">
          {#each asks(plugin) as p (p)}
            <li><span class="perm">{PERMISSIONS[p] ?? p}</span> <span class="mono">{p}</span></li>
          {/each}
        </ul>
      {:else}
        <p class="note">Nothing: it can only answer its own /commands and show you lines.</p>
      {/if}
      {#if plugin.status === 'needsApproval'}
        <p class="note warn">This version asks for more than you allowed before, so it's off until you allow it again.</p>
      {/if}
    </section>

    <section class="group">
      <h3>Where it can act</h3>
      <Segmented
        label="Allowed in"
        options={[
          { value: 'everywhere', label: 'Everywhere' },
          { value: 'only', label: 'Only some conversations' },
        ]}
        value={plugin.scope?.kind ?? 'everywhere'}
        onchange={(kind) => setScope(plugin.id, kind === 'only' ? { kind: 'only', places: [] } : { kind: 'everywhere' })}
      />
      {#if plugin.scope?.kind === 'only'}
        {#if places(plugin).length}
          <ul class="places">
            {#each places(plugin) as pl, i (`${pl.network}/${pl.buffer ?? ''}`)}
              {@const name = placeName(pl)}
              <li>
                <span class="what">{name.what}</span>
                {#if name.where}<span class="where">{name.where}</span>{/if}
                <button type="button" class="remove" aria-label="Stop allowing it in {name.what}" disabled={busy} onclick={() => removePlace(plugin, i)}>Remove</button>
              </li>
            {/each}
          </ul>
        {:else}
          <p class="note warn">Nowhere yet: it runs, but sees nothing and can't act until you add a place.</p>
        {/if}
        {#if networkList().length}
          <form class="add" onsubmit={(e) => (e.preventDefault(), addPlace(plugin))}>
            <label class="field">
              <span>Network</span>
              <select value={addNet?.id} onchange={(e) => ((addNetwork = Number(e.currentTarget.value)), (addBuffer = WHOLE))}>
                {#each networkList() as n (n.id)}<option value={n.id}>{displayName(n)}</option>{/each}
              </select>
            </label>
            <label class="field grow">
              <span>Conversation</span>
              <select bind:value={addBuffer}>
                <option value={WHOLE}>The whole network</option>
                {#each addChoices as b (b.key)}<option value={b.name}>{b.name}</option>{/each}
              </select>
            </label>
            <button class="btn primary" type="submit" disabled={busy || !addNet || covered(plugin, addNet.id, addBuffer)}>Allow</button>
          </form>
        {/if}
        <p class="note">
          Outside these places it isn't told about messages, its commands don't run, it doesn't
          change what you send, and what it asks to send there is refused. Raw IRC commands are
          allowed on a network only if the whole network or a conversation on it is listed.
        </p>
      {:else}
        <p class="note">Every channel and conversation on every network, including ones you join later.</p>
      {/if}
    </section>

    {#if plugin.manifest?.commands.length}
      <section class="group">
        <h3>Commands it adds</h3>
        {#each plugin.manifest.commands as c (c.name)}
          <p class="command"><span class="mono">/{c.name}{c.usage ? ` ${c.usage}` : ''}</span> {c.description}</p>
        {/each}
      </section>
    {/if}

    {#if plugin.problem || plugin.log.length}
      <section class="group">
        <h3>Problems</h3>
        {#if plugin.problem}<p class="note error">{plugin.problem}</p>{/if}
        {#each plugin.log as line, i (i)}<p class="note mono">{line}</p>{/each}
      </section>
    {/if}

    {#if error}<p class="note error" role="alert">{error}</p>{/if}
    <div class="buttons">
      {#if plugin.status === 'on'}
        <button type="button" class="btn secondary" disabled={busy} onclick={() => setOn(plugin.id, false)}>Turn off</button>
      {:else if plugin.manifest}
        <button type="button" class="btn primary" disabled={busy} onclick={() => setOn(plugin.id, true)}>
          {asks(plugin).length ? 'Allow and turn on' : 'Turn on'}
        </button>
      {/if}
      <button type="button" class="btn secondary" disabled={busy} onclick={() => ((editing = null), (error = ''))}>Back</button>
    </div>
  </SettingsPage>
{:else}
  <SettingsPage
    title="Plugins"
    blurb="A plugin is a folder holding a plugin.json and a plugin.wasm. Installing one grants it nothing: it starts turned off."
    {busy}
    ondone={() => !busy && ondone()}
  >
    <div class="buttons">
      <button type="button" class="btn primary" disabled={busy} onclick={install}>Install from folder</button>
      <button type="button" class="btn secondary" disabled={busy} onclick={openFolder}>Open plugins folder</button>
    </div>

    {#if !app.plugins.length}
      <p class="note">Nothing installed. Plugins run sandboxed and can do only what you allow; see docs/plugins to write one.</p>
    {:else}
      <ul class="list">
        {#each app.plugins as p (p.id)}
          {@const s = summary(p)}
          <li>
            <div class="about">
              <h3>{p.manifest?.name ?? p.id} {#if p.manifest?.version}<span class="mono version">{p.manifest.version}</span>{/if}</h3>
              {#if p.manifest?.description}<p class="description">{p.manifest.description}</p>{/if}
              {#each p.manifest?.commands ?? [] as c (c.name)}
                <p class="command"><span class="mono">/{c.name}</span> {c.description}</p>
              {/each}
              <p class="status {s.tone}">{s.text}</p>
            </div>
            <div class="actions">
              {#if confirming === p.id}
                <button type="button" class="btn danger" aria-label="Remove {p.manifest?.name ?? p.id} and its data" disabled={busy} onclick={() => ((confirming = null), remove(p.id))}>Remove</button>
                <button type="button" class="btn secondary" disabled={busy} onclick={() => (confirming = null)}>Keep</button>
              {:else}
                <button type="button" class="btn secondary" aria-label="Permissions for {p.manifest?.name ?? p.id}" disabled={busy} onclick={() => ((error = ''), (editing = p.id))}>Permissions</button>
                <button type="button" class="btn secondary" aria-label="Remove {p.manifest?.name ?? p.id}" disabled={busy} onclick={() => (confirming = p.id)}>Remove</button>
              {/if}
            </div>
          </li>
        {/each}
      </ul>
    {/if}
    {#if error}<p class="note error" role="alert">{error}</p>{/if}
  </SettingsPage>
{/if}

<style>
  .buttons {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }
  .list {
    display: flex;
    flex-direction: column;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .list li {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 16px;
    padding: 12px 0;
    border-top: 1px solid var(--border);
  }
  .list li:first-child {
    border-top: 0;
  }
  .about {
    display: flex;
    flex-direction: column;
    gap: 4px;
    min-width: 0;
  }
  h3 {
    margin: 0;
    font-size: 13px;
    font-weight: 500;
  }
  .version {
    color: var(--fg-faint);
    font-weight: 400;
  }
  .description {
    margin: 0;
    font-size: 12px;
    color: var(--fg-muted);
  }
  .command {
    margin: 0;
    font-size: 11px;
    color: var(--fg-faint);
  }
  .command .mono {
    color: var(--fg-muted);
  }
  .status {
    margin: 0;
    font-size: 11px;
  }
  .status.muted {
    color: var(--fg-faint);
  }
  .status.warn {
    color: var(--warn);
  }
  .status.error {
    color: var(--error);
  }
  .actions {
    display: flex;
    flex-shrink: 0;
    gap: 8px;
  }
  .perms {
    display: flex;
    flex-direction: column;
    gap: 6px;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .perm {
    font-size: 13px;
  }
  .places {
    display: flex;
    flex-direction: column;
    gap: 4px;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .places li {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 6px 10px;
    border-radius: var(--radius);
    background: var(--bg-elevated);
    font-size: 13px;
  }
  .places .what {
    flex: 1;
  }
  .places .where {
    color: var(--fg-faint);
    font-size: 12px;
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
  .add {
    display: flex;
    align-items: flex-end;
    gap: 8px;
  }
  .grow {
    flex: 1;
  }
  .mono {
    font-family: var(--font-mono);
    font-size: 11px;
    color: var(--fg-faint);
  }
</style>
