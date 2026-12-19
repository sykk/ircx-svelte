# Themes

A theme is a folder holding:

- `theme.json`: `name`, `author`, `version`, and `"appearance": "dark"` or `"light"`
- `theme.css`: custom properties in `:root { ... }` blocks (nothing else is read)
- `ui.css` *(optional)*: extra rules, added while the theme is in use. Scope them
  with `[data-theme='<folder name>']`.

Neither stylesheet can load anything: a theme with `@import` or `url()` isn't offered,
and Settings → Appearance says why.

Install one with **Install a theme** in Settings → Appearance, or copy its folder into the
themes folder (**Open themes folder** there):

```
~/.local/share/io.github.sykk.ircx/themes/      (Linux)
%APPDATA%\io.github.sykk.ircx\themes\            (Windows)
~/Library/Application Support/io.github.sykk.ircx/themes/   (macOS)
```

It appears without a restart, and edits to its files apply as you save them.
[`neon/`](neon/) is an example.

## Tokens

Anything a theme leaves out keeps the built-in value for its appearance
(see the top of `app/src/app.css`).

| Token | Used for |
|---|---|
| `--bg`, `--bg-sidebar`, `--bg-elevated`, `--bg-overlay` | Window, sidebar, inputs and cards, the settings panel |
| `--bg-hover`, `--bg-active` | Hovered and selected rows |
| `--border`, `--border-strong` | Dividers, control outlines |
| `--fg`, `--fg-muted`, `--fg-faint` | Text, secondary text, timestamps and hints |
| `--accent`, `--accent-text` | Buttons and focus; accent-coloured text |
| `--link` | Links in messages |
| `--ok`, `--warn`, `--error` | Connection state, warnings, errors |
| `--highlight`, `--highlight-bg` | Mentions, the "New messages" line |
| `--nick-lightness` | Lightness of nick colours (e.g. `66%` dark, `38%` light) |
| `--font`, `--font-mono`, `--radius` | Faces and corner rounding |
| `--shadow-overlay` | The settings panel's shadow |

ircx-old's token names (`--surface-base`, `--text-primary`, `--danger`, ...) are read too,
so its themes work here.
