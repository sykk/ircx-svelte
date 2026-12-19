<script>
  import { invoke } from '@tauri-apps/api/core';
  import { onMount } from 'svelte';
  import { fold } from '../../lib/irc-format.js';
  import { currentNetwork, displayName, networkList, presence } from '../../state.svelte.js';
  import CheckField from './CheckField.svelte';
  import SettingsPage from './SettingsPage.svelte';
  import TypedList from './TypedList.svelte';

  let { ondone } = $props();

  /** The saved settings (plus trayAvailable), or null while loading. */
  let s = $state(null);
  let error = $state('');
  let busy = $state(false);
  let watchNetwork = $state(currentNetwork()?.id ?? networkList()[0]?.id ?? null);
  let watchTyped = $state('');

  onMount(async () => {
    try {
      s = await invoke('app_settings');
    } catch (e) {
      error = `Couldn't read the notification settings: ${e}`;
    }
  });

  /** Saves a change; on failure, shows why and puts the old values back. */
  async function save(change) {
    const before = $state.snapshot(s);
    Object.assign(s, change);
    busy = true;
    try {
      const { trayAvailable, ...settings } = $state.snapshot(s);
      s = await invoke('set_app_settings', { settings });
      error = '';
    } catch (e) {
      s = before;
      error = String(e);
    } finally {
      busy = false;
    }
  }

  async function watch(network, nick, on) {
    try {
      await invoke('set_watched', { network, nick, watch: on });
      error = '';
      return true;
    } catch (e) {
      error = String(e);
      return false;
    }
  }

  async function addWatch(e) {
    e.preventDefault();
    const nick = watchTyped.trim();
    if (!nick || watchNetwork == null) return;
    if (await watch(watchNetwork, nick, true)) watchTyped = '';
  }

  const watched = $derived(
    networkList().flatMap((n) => (n.info.settings.monitor ?? []).map((nick) => ({ n, nick }))),
  );
  const alreadyWatched = $derived(
    watched.some((w) => w.n.id === watchNetwork && fold(w.nick) === fold(watchTyped.trim())),
  );
</script>

<SettingsPage title="Notifications" blurb="What raises a conversation, and what's allowed to interrupt you." {ondone} {busy}>
  {#if error}<p class="note error" role="alert">{error}</p>{/if}

  {#if s}
    <TypedList
      title="Words that raise a conversation"
      label="Add a word"
      addLabel="Add word"
      placeholder="deploy"
      items={s.highlightWords}
      empty="Nothing yet. Your nickname raises a conversation on its own, and always will."
      note="A word is matched the way your nickname is: whole, and whatever the case. Adding deploy finds “Deploy failed” and leaves “redeployed” alone."
      onchange={(highlightWords) => save({ highlightWords })}
    />

    <TypedList
      title="People who never raise one"
      label="Add a nickname"
      addLabel="Add nickname"
      placeholder="NickServ"
      items={s.hushedNicks}
      empty="Nothing yet. Anybody may raise a conversation by naming you."
      note="Nothing they say highlights you or sends a notification. You still see every line: this isn't ignoring them."
      onchange={(hushedNicks) => save({ hushedNicks })}
    />

    <section class="group">
      <h3>What interrupts you</h3>
      <CheckField
        label="Notify me about highlights"
        hint="Your nickname, or one of the words above, in a channel."
        checked={s.notifyHighlights}
        onchange={(notifyHighlights) => save({ notifyHighlights })}
      />
      <CheckField
        label="Notify me about direct messages"
        hint="Any message in a private conversation."
        checked={s.notifyDirectMessages}
        onchange={(notifyDirectMessages) => save({ notifyDirectMessages })}
      />
      <CheckField
        label="Notify me when watched nicks come online"
        hint="The first status after connecting is silent; a later return sends a notification."
        checked={s.notifyWatchedOnline}
        onchange={(notifyWatchedOnline) => save({ notifyWatchedOnline })}
      />
      <CheckField
        label="Use quiet hours"
        hint="No desktop notifications during this local-time range. Unread counts still change."
        checked={s.quietHours !== null}
        onchange={(on) => save({ quietHours: on ? { start: '22:00', end: '07:00' } : null })}
      />
      {#if s.quietHours}
        <div class="pair">
          <label class="field">
            <span>Quiet from</span>
            <input type="time" value={s.quietHours.start} onchange={(e) => save({ quietHours: { ...s.quietHours, start: e.currentTarget.value } })} />
          </label>
          <label class="field">
            <span>Quiet until</span>
            <input type="time" value={s.quietHours.end} onchange={(e) => save({ quietHours: { ...s.quietHours, end: e.currentTarget.value } })} />
          </label>
        </div>
      {/if}
      <p class="note">Nothing arrives for the conversation you're looking at while the window has focus.</p>
    </section>

    <section class="group">
      <h3>Typing</h3>
      <CheckField
        label="Let people see when you're typing"
        hint="People whose client shows it see “… is typing” while you write to them. You still see them typing either way."
        checked={s.sendTyping}
        onchange={(sendTyping) => save({ sendTyping })}
      />
    </section>

    <section class="group">
      <h3>When you close the window</h3>
      <CheckField
        label="Keep ircx running in the tray"
        hint="Your connections stay up and notifications keep arriving. Quit from the tray icon's menu."
        checked={s.closeToTray && s.trayAvailable}
        disabled={!s.trayAvailable}
        onchange={(closeToTray) => save({ closeToTray })}
      />
      {#if !s.trayAvailable}
        <p class="note">
          This desktop gave ircx no tray icon, so closing the window quits. On Linux, installing
          libayatana-appindicator adds one.
        </p>
      {/if}
    </section>
  {/if}

  <section class="group">
    <h3>Watched nicks</h3>
    {#if networkList().length === 0}
      <p class="note">Add a network first.</p>
    {:else}
      <form class="add" onsubmit={addWatch}>
        <label class="field">
          <span>Network</span>
          <select bind:value={watchNetwork}>
            {#each networkList() as n (n.id)}
              <option value={n.id}>{displayName(n)}</option>
            {/each}
          </select>
        </label>
        <label class="field grow">
          <span>Nickname</span>
          <input bind:value={watchTyped} placeholder="alice" />
        </label>
        <button class="btn primary" type="submit" disabled={!watchTyped.trim() || alreadyWatched}>Watch</button>
      </form>
    {/if}
    {#if watched.length === 0}
      <p class="note">
        Nobody yet. Watched nicks show a dot in the sidebar when they're online. You can also type
        /monitor +nick.
      </p>
    {:else}
      <ul>
        {#each watched as { n, nick } (`${n.id}/${nick}`)}
          {@const on = presence(n, nick)}
          <li>
            <span class="dot" class:online={on} title={on ? 'Online' : 'Offline, or not connected'}></span>
            <span class="nick">{nick}</span>
            <span class="where">{displayName(n)}</span>
            <button type="button" class="remove" aria-label="Stop watching {nick}" onclick={() => watch(n.id, nick, false)}>Remove</button>
          </li>
        {/each}
      </ul>
      <p class="note">Online status needs a server that supports MONITOR (most modern ones do).</p>
    {/if}
  </section>
</SettingsPage>

<style>
  .pair {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 8px;
    max-width: 360px;
  }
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
    gap: 10px;
    padding: 6px 10px;
    border-radius: var(--radius);
    background: var(--bg-elevated);
    font-size: 13px;
  }
  .nick {
    flex: 1;
  }
  .where {
    color: var(--fg-faint);
    font-size: 12px;
  }
  .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--fg-faint);
  }
  .dot.online {
    background: var(--ok);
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
