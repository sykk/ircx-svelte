<script>
  // Laid out like ircx-old's Appearance page: a sample conversation beside a
  // rail of controls in three tabs. There's no Apply: each control saves and
  // takes effect as it's used, and the preview shows what it did.
  import { invoke } from '@tauri-apps/api/core';
  import { open } from '@tauri-apps/plugin-dialog';
  import { ACCENTS, SCALES, TEXT_SIZES, themeFor } from '../../lib/theme.js';
  import { app, reloadThemes, setAppearance } from '../../state.svelte.js';
  import AppearancePreview from './AppearancePreview.svelte';
  import CheckField from './CheckField.svelte';
  import Segmented from './Segmented.svelte';
  import SettingsPage from './SettingsPage.svelte';
  import ThemeCards from './ThemeCards.svelte';

  let { ondone } = $props();

  const TABS = [
    { id: 'style', name: 'Style' },
    { id: 'messages', name: 'Messages' },
    { id: 'text', name: 'Text & scale' },
  ];
  let tab = $state('style');
  let error = $state('');
  let installing = $state(false);

  const a = $derived(app.appearance);
  const current = $derived(themeFor(a, app.themes));

  async function set(change) {
    try {
      await setAppearance(change);
      error = '';
    } catch (e) {
      error = `Couldn't save that: ${e}`;
    }
  }

  async function install() {
    error = '';
    let source;
    try {
      source = await open({ directory: true, title: 'Choose a theme folder' });
    } catch (e) {
      error = `Couldn't open the folder picker: ${e}`;
      return;
    }
    if (!source) return;
    installing = true;
    try {
      const id = await invoke('install_theme', { source });
      await reloadThemes();
      const broken = app.brokenThemes.find((t) => t.id === id);
      if (broken) error = `${id} was installed, but it can't be used yet (see below).`;
      else await set({ theme: id });
    } catch (e) {
      error = String(e);
    } finally {
      installing = false;
    }
  }

  async function openFolder() {
    error = '';
    try {
      await invoke('open_themes_folder');
    } catch (e) {
      error = String(e);
    }
  }

  /** The next size up or down a list, from where the value sits in it. */
  function step(list, value, by) {
    const at = list.findLastIndex((v) => v <= value);
    return list[Math.min(list.length - 1, Math.max(0, (at < 0 ? 0 : at) + by))];
  }
</script>

{#snippet stepper(label, list, value, unit, onpick)}
  <div class="field">
    <span>{label}</span>
    <div class="stepper" role="group" aria-label={label}>
      <button type="button" class="btn secondary" aria-label="Smaller" disabled={value <= list[0]} onclick={() => onpick(step(list, value, -1))}>−</button>
      <output>{value}{unit}</output>
      <button type="button" class="btn secondary" aria-label="Larger" disabled={value >= list[list.length - 1]} onclick={() => onpick(step(list, value, 1))}>+</button>
    </div>
  </div>
{/snippet}

<SettingsPage title="Appearance" blurb="What the window looks like, and how a conversation is set in it. Every change is applied as you make it." {ondone}>
  {#if error}<p class="note error" role="alert">{error}</p>{/if}

  <div class="layout">
    <div class="preview">
      <AppearancePreview />
    </div>

    <div class="rail">
      <div class="tabs" role="tablist" aria-label="Appearance controls">
        {#each TABS as t (t.id)}
          <button type="button" role="tab" aria-selected={tab === t.id} class:chosen={tab === t.id} onclick={() => (tab = t.id)}>{t.name}</button>
        {/each}
      </div>

      <div class="panel" role="tabpanel" aria-label={TABS.find((t) => t.id === tab).name}>
        {#if tab === 'style'}
          <section class="group">
            <h3>Theme</h3>
            <ThemeCards themes={app.themes} chosen={current.id} onchoose={(id) => set({ theme: id })} />
            <div class="buttons">
              <button type="button" class="btn secondary" disabled={installing} onclick={install}>{installing ? 'Installing…' : 'Install a theme'}</button>
              <button type="button" class="btn secondary" onclick={openFolder}>Open themes folder</button>
            </div>
            <p class="note">
              A theme is a folder holding a theme.json and a theme.css. Copy one into the themes folder and it appears
              here without a restart; edits to it apply as you save them.
            </p>
          </section>

          <section class="group">
            <h3>Accent</h3>
            <div class="accents" role="radiogroup" aria-label="Accent colour">
              <button type="button" role="radio" class="own" aria-checked={a.accent == null} class:chosen={a.accent == null} onclick={() => set({ accent: null })}>Theme's own</button>
              {#each ACCENTS as acc (acc.name)}
                <button
                  type="button"
                  role="radio"
                  class="swatch"
                  aria-checked={a.accent === acc.name}
                  class:chosen={a.accent === acc.name}
                  aria-label={acc.name}
                  title={acc.name}
                  style:background={acc.base}
                  onclick={() => set({ accent: acc.name })}
                ></button>
              {/each}
            </div>
          </section>

          {#if app.brokenThemes.length}
            <section class="group">
              <h3>Themes that wouldn't load</h3>
              {#each app.brokenThemes as t (t.id)}
                <div class="broken">
                  <span class="mono">{t.id}</span>
                  {#each t.problems as p (p)}<p class="note error">{p}</p>{/each}
                </div>
              {/each}
            </section>
          {/if}
        {:else if tab === 'messages'}
          <section class="group">
            <h3>Density</h3>
            <Segmented
              label="Space between lines"
              value={a.density}
              options={[
                { value: 'compact', label: 'Compact' },
                { value: 'comfortable', label: 'Comfortable' },
                { value: 'spacious', label: 'Spacious' },
              ]}
              onchange={(v) => set({ density: v })}
            />
          </section>
          <section class="group">
            <h3>Timeline</h3>
            <Segmented
              label="Timestamps"
              value={a.timestamps}
              options={[
                { value: 'off', label: 'Off' },
                { value: 'short', label: 'Minutes' },
                { value: 'seconds', label: 'Seconds' },
              ]}
              onchange={(v) => set({ timestamps: v })}
            />
            <Segmented
              label="Clock"
              value={a.clock}
              options={[
                { value: 'system', label: 'System' },
                { value: '12h', label: '12-hour' },
                { value: '24h', label: '24-hour' },
              ]}
              onchange={(v) => set({ clock: v })}
            />
            <CheckField
              label="Nickname colours"
              hint="Each nick keeps one colour everywhere."
              checked={a.nickColors}
              onchange={(v) => set({ nickColors: v })}
            />
            <CheckField
              label="IRC colours and emphasis"
              hint="Colours, bold and italics people put in messages."
              checked={a.ircFormatting}
              onchange={(v) => set({ ircFormatting: v })}
            />
          </section>
        {:else}
          <section class="group">
            <h3>Type</h3>
            {@render stepper('Message text', TEXT_SIZES, a.textSize, 'px', (v) => set({ textSize: v }))}
          </section>
          <section class="group">
            <h3>Window scale</h3>
            {@render stepper('Everything in the window', SCALES, a.scale, '%', (v) => set({ scale: v }))}
          </section>
          <section class="group">
            <h3>Sidebar</h3>
            <CheckField
              label="Compact sidebar"
              hint="A narrower network and channel list."
              checked={a.compactSidebar}
              onchange={(v) => set({ compactSidebar: v })}
            />
          </section>
        {/if}
      </div>
    </div>
  </div>
</SettingsPage>

<style>
  .layout {
    display: grid;
    grid-template-columns: minmax(0, 1.5fr) minmax(280px, 1fr);
    align-items: start;
    gap: 20px;
  }
  @media (max-width: 900px) {
    .layout {
      grid-template-columns: minmax(0, 1fr);
    }
  }
  .preview {
    position: sticky;
    top: 0;
    min-width: 0;
  }
  .rail {
    border: 1px solid var(--border-strong);
    border-radius: 8px;
    min-width: 0;
  }
  .tabs {
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    padding: 0 8px;
    border-bottom: 1px solid var(--border);
  }
  .tabs button {
    padding: 12px 4px;
    border: 0;
    border-bottom: 2px solid transparent;
    background: none;
    color: var(--fg-faint);
    font-size: 12px;
    cursor: pointer;
  }
  .tabs button:hover {
    color: var(--fg);
  }
  .tabs button.chosen {
    border-bottom-color: var(--accent);
    color: var(--accent-text);
  }
  .panel {
    display: flex;
    flex-direction: column;
    gap: 16px;
    padding: 0 16px 16px;
  }
  .panel > .group:first-child {
    border-top: 0;
  }
  .buttons {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }
  .accents {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
  }
  .accents button {
    cursor: pointer;
  }
  .swatch {
    width: 24px;
    height: 24px;
    border: 1px solid var(--border-strong);
    border-radius: 4px;
  }
  .own {
    height: 24px;
    padding: 0 8px;
    border: 1px solid var(--border-strong);
    border-radius: 4px;
    background: none;
    color: var(--fg-muted);
    font-size: 12px;
  }
  .accents .chosen {
    outline: 2px solid var(--fg);
    outline-offset: 2px;
  }
  .stepper {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .stepper .btn {
    width: 32px;
    padding: 0;
    font-size: 16px;
  }
  output {
    min-width: 48px;
    text-align: center;
    color: var(--fg);
    font-size: 13px;
    font-variant-numeric: tabular-nums;
  }
  .broken {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .mono {
    font-family: var(--font-mono);
    font-size: 12px;
  }
</style>
