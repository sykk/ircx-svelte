// Parses mIRC formatting codes into styled segments and finds links.
// The UI renders segments as text nodes (never as HTML), so message text
// can't inject markup.

// Colors 0-15, then the extended 16-98 palette.
const COLORS = [
  '#ffffff', '#000000', '#00007f', '#009300', '#ff0000', '#7f0000', '#9c009c', '#fc7f00',
  '#ffff00', '#00fc00', '#009393', '#00ffff', '#0000fc', '#ff00ff', '#7f7f7f', '#d2d2d2',
  '#470000', '#472100', '#474700', '#324700', '#004700', '#00472c', '#004747', '#002747', '#000047', '#2e0047', '#470047', '#47002a',
  '#740000', '#743a00', '#747400', '#517400', '#007400', '#007449', '#007474', '#004074', '#000074', '#4b0074', '#740074', '#740045',
  '#b50000', '#b56300', '#b5b500', '#7db500', '#00b500', '#00b571', '#00b5b5', '#0063b5', '#0000b5', '#7500b5', '#b500b5', '#b5006b',
  '#ff0000', '#ff8c00', '#ffff00', '#b2ff00', '#00ff00', '#00ffa0', '#00ffff', '#008cff', '#0000ff', '#a500ff', '#ff00ff', '#ff0098',
  '#ff5959', '#ffb459', '#ffff71', '#cfff60', '#6fff6f', '#65ffc9', '#6dffff', '#59b4ff', '#5959ff', '#c459ff', '#ff66ff', '#ff59bc',
  '#ff9c9c', '#ffd39c', '#ffff9c', '#e2ff9c', '#9cff9c', '#9cffdb', '#9cffff', '#9cd3ff', '#9c9cff', '#dc9cff', '#ff9cff', '#ff94d3',
  '#000000', '#131313', '#282828', '#363636', '#4d4d4d', '#656565', '#818181', '#9f9f9f', '#bcbcbc', '#e2e2e2', '#ffffff',
];

const color = (n) => (n >= 0 && n < COLORS.length ? COLORS[n] : null); // 99 = default

const URL_RE = /\bhttps?:\/\/[^\s<>"'\x00-\x1f]+/gi;

/** Removes a trailing ".", ")" etc. that is probably punctuation, not part of the URL. */
function trimUrl(url) {
  while (/[.,;:!?'")\]]$/.test(url)) {
    const last = url[url.length - 1];
    if (last === ')' && url.split('(').length > url.split(')').length - 1) break; // balanced (...)
    url = url.slice(0, -1);
  }
  return url;
}

/**
 * @returns {{text: string, link?: string, bold?: boolean, italic?: boolean, underline?: boolean,
 *            strike?: boolean, mono?: boolean, fg?: string|null, bg?: string|null}[]}
 */
export function parseIrc(text) {
  const segments = [];
  let style = {};
  let buf = '';
  const flush = () => {
    if (buf) segments.push({ text: buf, ...style });
    buf = '';
  };
  const toggle = (key) => {
    flush();
    style = { ...style, [key]: !style[key] };
  };

  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    switch (c) {
      case '\x02': toggle('bold'); break;
      case '\x1d': toggle('italic'); break;
      case '\x1f': toggle('underline'); break;
      case '\x1e': toggle('strike'); break;
      case '\x11': toggle('mono'); break;
      case '\x16': toggle('reverse'); break;
      case '\x0f': flush(); style = {}; break;
      case '\x03': {
        flush();
        const m = /^(\d{1,2})(?:,(\d{1,2}))?/.exec(text.slice(i + 1));
        if (!m) {
          style = { ...style, fg: null, bg: null };
        } else {
          style = { ...style, fg: color(+m[1]), bg: m[2] !== undefined ? color(+m[2]) : style.bg };
          i += m[0].length;
        }
        break;
      }
      case '\x04': {
        flush();
        const m = /^([0-9a-f]{6})(?:,([0-9a-f]{6}))?/i.exec(text.slice(i + 1));
        if (!m) {
          style = { ...style, fg: null, bg: null };
        } else {
          style = { ...style, fg: '#' + m[1], bg: m[2] ? '#' + m[2] : style.bg };
          i += m[0].length;
        }
        break;
      }
      default:
        // Drop other control characters (e.g. stray CTCP \x01).
        if (c >= ' ' || c === '\t') buf += c;
    }
  }
  flush();
  return segments.flatMap(splitLinks);
}

function splitLinks(seg) {
  const out = [];
  let last = 0;
  for (const m of seg.text.matchAll(URL_RE)) {
    const url = trimUrl(m[0]);
    if (m.index > last) out.push({ ...seg, text: seg.text.slice(last, m.index) });
    out.push({ ...seg, text: url, link: url });
    last = m.index + url.length;
  }
  if (last === 0) return [seg];
  if (last < seg.text.length) out.push({ ...seg, text: seg.text.slice(last) });
  return out;
}

/** Inline CSS for a segment. */
export function segmentStyle(s) {
  let fg = s.fg;
  let bg = s.bg;
  if (s.reverse) [fg, bg] = [bg ?? 'var(--bg)', fg ?? 'var(--fg)'];
  const parts = [];
  if (fg) parts.push(`color:${fg}`);
  if (bg) parts.push(`background:${bg}`);
  if (s.bold) parts.push('font-weight:700');
  if (s.italic) parts.push('font-style:italic');
  const deco = [s.underline && 'underline', s.strike && 'line-through'].filter(Boolean).join(' ');
  if (deco) parts.push(`text-decoration:${deco}`);
  if (s.mono) parts.push('font-family:var(--font-mono)');
  return parts.join(';');
}

/** Plain text, for previews and notifications. */
export function stripIrc(text) {
  return parseIrc(text).map((s) => s.text).join('');
}

/** Case-folds a buffer name the same way the core does (RFC 1459). */
export function fold(name) {
  return name.toLowerCase().replace(/[[\]\\~]/g, (c) => ({ '[': '{', ']': '}', '\\': '|', '~': '^' })[c]);
}

/** A stable color per nick, readable in light and dark themes. */
export function nickColor(nick) {
  let h = 0;
  for (const c of (nick ?? '').toLowerCase()) h = (h * 31 + c.charCodeAt(0)) >>> 0;
  return `hsl(${h % 360} 65% var(--nick-lightness))`;
}
