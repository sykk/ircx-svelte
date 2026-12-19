// Themes and the rest of the Appearance settings.
//
// A theme only sets the CSS custom properties in app.css (the "tokens"). The
// built-in ones are System, Dark and Light; installed ones are folders in the
// themes folder (see app/src-tauri/src/themes.rs), laid out as in ircx-old:
//
//   theme.json  { "name", "author", "version", "appearance": "dark" | "light" }
//   theme.css   :root { --bg: #101014; --accent: #00ffd5; ... }
//   ui.css      optional extra rules, added while the theme is in use
//
// Only custom properties are taken from theme.css, and nothing that loads a
// file (`url()`, `@import`) is taken from either stylesheet.

export const BUILT_IN = [
  { id: 'system', name: 'System', appearance: 'system', builtIn: true },
  { id: 'dark', name: 'Dark', appearance: 'dark', builtIn: true },
  { id: 'light', name: 'Light', appearance: 'light', builtIn: true },
];

/** The accents offered as one click. `lift` is the accent text colour on a
 *  dark theme, `drop` on a light one. */
export const ACCENTS = [
  { name: 'Indigo', base: '#5865f2', lift: '#8b95ff', drop: '#4752c4' },
  { name: 'Sky', base: '#4493f8', lift: '#58a6ff', drop: '#1f6feb' },
  { name: 'Jade', base: '#3fb950', lift: '#56d364', drop: '#238636' },
  { name: 'Violet', base: '#a371f7', lift: '#bc8cff', drop: '#8250df' },
  { name: 'Rose', base: '#f778ba', lift: '#ff9bce', drop: '#bf3989' },
  { name: 'Amber', base: '#e3963f', lift: '#f0b072', drop: '#bb7526' },
  { name: 'Slate', base: '#8b949e', lift: '#a8b1bb', drop: '#6e7781' },
];

export const DEFAULT_APPEARANCE = {
  theme: 'system',
  accent: null,
  density: 'comfortable',
  timestamps: 'short',
  clock: 'system',
  nickColors: true,
  ircFormatting: true,
  textSize: 14,
  scale: 100,
  compactSidebar: false,
};

export const TEXT_SIZES = [11, 12, 13, 14, 15, 16, 18, 20];
export const SCALES = [80, 90, 100, 110, 125, 150, 175, 200];

/** ircx-old's token names, so its themes work here too. */
const ALIASES = {
  '--surface-base': '--bg',
  '--surface-sidebar': '--bg-sidebar',
  '--surface-raised': '--bg-elevated',
  '--surface-overlay': '--bg-overlay',
  '--surface-hover': '--bg-hover',
  '--surface-active': '--bg-active',
  '--border-default': '--border',
  '--text-primary': '--fg',
  '--text-secondary': '--fg-muted',
  '--text-muted': '--fg-faint',
  '--accent-hover': '--accent-text',
  '--success': '--ok',
  '--warning': '--warn',
  '--danger': '--error',
  '--divider-unread': '--highlight',
  '--mention-bg': '--highlight-bg',
};

/** Whether a stylesheet would load something (a font, an image, another
 *  stylesheet). Themes mustn't fetch anything. */
const LOADS = /@import|url\s*\(|image-set\s*\(|expression\s*\(|javascript:|<\//i;

const stripComments = (css) => css.replace(/\/\*[\s\S]*?\*\//g, '');

/**
 * Checks one theme folder as read from disk (`{ id, manifest, stylesheet,
 * uiStylesheet }`). Returns `{ id, name, author, appearance, tokens, ui,
 * problems }`; a theme with problems isn't offered.
 */
export function parseTheme(source) {
  const problems = [];
  let manifest = {};
  if (!source.manifest.trim()) {
    problems.push('theme.json is missing or empty.');
  } else {
    try {
      manifest = JSON.parse(source.manifest);
    } catch (e) {
      problems.push(`theme.json isn't valid JSON: ${e.message}`);
    }
    if (!manifest || typeof manifest !== 'object' || Array.isArray(manifest)) {
      if (!problems.length) problems.push('theme.json should be an object: { "name": ..., "appearance": ... }.');
      manifest = {};
    }
  }
  const appearance = manifest.appearance;
  if (!problems.length && appearance !== 'dark' && appearance !== 'light') {
    problems.push('theme.json needs "appearance": "dark" or "light".');
  }

  const tokens = {};
  const css = stripComments(source.stylesheet);
  if (!css.trim()) {
    problems.push('theme.css is missing or empty.');
  } else if (LOADS.test(css)) {
    problems.push("theme.css can't load anything: no @import or url().");
  } else {
    for (const [, body] of css.matchAll(/:root\s*\{([^}]*)\}/g)) {
      for (const [, name, value] of body.matchAll(/(--[\w-]+)\s*:\s*([^;]+)/g)) {
        tokens[ALIASES[name] ?? name] = value.trim();
      }
    }
    if (!Object.keys(tokens).length) {
      problems.push('theme.css sets no tokens. Put them in a :root { --name: value; } block.');
    }
  }

  let ui = stripComments(source.uiStylesheet ?? '');
  if (LOADS.test(ui)) {
    problems.push("ui.css can't load anything: no @import or url().");
    ui = '';
  }

  return {
    id: source.id,
    name: typeof manifest.name === 'string' && manifest.name.trim() ? manifest.name.trim() : source.id,
    author: typeof manifest.author === 'string' ? manifest.author : '',
    appearance: appearance === 'light' ? 'light' : 'dark',
    tokens,
    ui: ui.trim(),
    problems,
  };
}

const systemScheme = () => (matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark');

/** The theme an appearance asks for: a built-in, an installed one, or System
 *  when the installed one has gone. */
export function themeFor(appearance, installed) {
  return (
    BUILT_IN.find((t) => t.id === appearance.theme) ??
    installed.find((t) => t.id === appearance.theme) ??
    BUILT_IN[0]
  );
}

/** "dark" or "light" for a theme (System follows the desktop). */
export const schemeOf = (theme) => (theme.appearance === 'system' ? systemScheme() : theme.appearance);

/** The tokens an accent sets, for a theme of this scheme. */
export function accentTokens(name, scheme) {
  const a = ACCENTS.find((x) => x.name === name);
  if (!a) return {};
  return { '--accent': a.base, '--accent-text': scheme === 'light' ? a.drop : a.lift };
}

let applied = [];

/** Puts an appearance into effect on the whole window. */
export function applyAppearance(appearance, installed) {
  const root = document.documentElement;
  const theme = themeFor(appearance, installed);
  const scheme = schemeOf(theme);

  for (const name of applied) root.style.removeProperty(name);
  const tokens = {
    ...(theme.tokens ?? {}),
    ...accentTokens(appearance.accent, scheme),
    '--text-size': `${appearance.textSize}px`,
  };
  for (const [name, value] of Object.entries(tokens)) root.style.setProperty(name, value);
  applied = Object.keys(tokens);

  root.dataset.scheme = scheme;
  root.dataset.theme = theme.id;
  root.dataset.density = appearance.density;
  root.dataset.sidebar = appearance.compactSidebar ? 'compact' : 'normal';
  root.style.zoom = appearance.scale === 100 ? '' : String(appearance.scale / 100);

  let style = document.getElementById('theme-ui');
  if (!style) {
    style = document.createElement('style');
    style.id = 'theme-ui';
    document.head.append(style);
  }
  style.textContent = theme.ui ?? '';
}

/** Calls `fn` when the desktop switches between light and dark. */
export function onSystemScheme(fn) {
  const query = matchMedia('(prefers-color-scheme: light)');
  query.addEventListener('change', fn);
  return () => query.removeEventListener('change', fn);
}

/** A message time as the appearance asks ("" when timestamps are off). */
export function formatTime(ms, appearance) {
  if (appearance.timestamps === 'off') return '';
  const options = { hour: '2-digit', minute: '2-digit' };
  if (appearance.timestamps === 'seconds') options.second = '2-digit';
  if (appearance.clock !== 'system') options.hour12 = appearance.clock === '12h';
  return new Date(ms).toLocaleTimeString([], options);
}
