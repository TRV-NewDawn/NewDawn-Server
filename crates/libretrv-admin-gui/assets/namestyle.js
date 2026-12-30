// The look of a player's name: ready-made styles, own HTML and CSS, and a preview.
import { api, el, form, load, notice, quick, read, refresh, section, sentence } from './ui.js';

const MARKUP_MAX = 1024;
const CSS_MAX = 2048;
const WAIT = 300;

const STYLES = [
  ['color', 'One color', ['#ffd700']],
  ['gradient', 'Gradient', ['#ff5fa2', '#5fd0ff']],
  ['rainbow', 'Rainbow', []],
  ['pulse', 'Pulse between two colors', ['#ffd700', '#ff7a1a']],
];

// The names that a page in the game gives to a browser's.
const TWEENS = { 'linear-in-out': 'linear', 'sine-in-out': 'ease-in-out', 'sine-in': 'ease-in', 'sine-out': 'ease-out' };

const plain = (text) => text.replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));
const channels = (color) => [1, 3, 5].map((at) => parseInt(color.slice(at, at + 2), 16));
const hex = (parts) => `#${parts.map((part) => Math.round(part).toString(16).padStart(2, '0')).join('')}`;

function hue(turn) {
  return hex([0, 8, 4].map((n) => {
    const k = (n + turn * 12) % 12;
    return 255 * (0.6 - 0.4 * Math.max(-1, Math.min(k - 3, 9 - k, 1)));
  }));
}

function letters(name, colorAt) {
  const all = [...name];
  return {
    markup: all.map((letter, i) => `<span class="c${i}">${plain(letter)}</span>`).join(''),
    css: all.map((_, i) => `.c${i}{color:${colorAt(i, all.length)}}`).join('\n'),
  };
}

function made(kind, name, [first, second]) {
  switch (kind) {
    case 'gradient': {
      const [from, to] = [channels(first), channels(second)];
      return letters(name, (i, count) => hex(from.map((part, at) => part + (to[at] - part) * (count > 1 ? i / (count - 1) : 0))));
    }
    case 'rainbow': return letters(name, (i, count) => hue(i / count));
    case 'pulse': return {
      markup: '',
      css: `@keyframes pulse {\n  from { color: ${first} }\n  50% { color: ${second} }\n  to { color: ${first} }\n}\n.name { animation: pulse 2s ease-in-out infinite }`,
    };
    default: return { markup: '', css: `.name { color: ${first} }` };
  }
}

function effects(value) {
  const shadows = [];
  for (const [, kind, inner] of value.matchAll(/(\w+)\(([^)]*)\)/g)) {
    const sizes = inner.split(' ');
    const color = sizes.pop();
    const [a, b, x = '0px', y = '0px'] = sizes;
    if (kind === 'shadow') shadows.push(`${a} ${b} 0 ${color}`);
    else if (kind === 'glow') shadows.push(`${x} ${y} ${b || a} ${color}`);
    else for (const [dx, dy] of [[1, 0], [-1, 0], [0, 1], [0, -1]]) shadows.push(`calc(${a} * ${dx}) calc(${a} * ${dy}) 0 ${color}`);
  }
  return shadows.join(', ') || 'none';
}

// The server's checked CSS, as a browser knows it.
function forBrowser(css) {
  return css
    .replace(/(-?[\d.]+)dp\b/g, '$1px')
    .replace(/font-effect: ([^;]*);/g, (_, value) => `text-shadow: ${effects(value)};`)
    .replace(/\b(linear-in-out|sine-in-out|sine-in|sine-out)\b/g, (own) => TWEENS[own]);
}

// The server's checked HTML, which has only spans and text in it, made part by part.
function drawn(markup) {
  const top = el('span');
  let at = top;
  for (const [, given, end, text] of markup.matchAll(/<span([^>]*)>|(<\/span>)|([^<]+)/g)) {
    if (end) at = at.parentNode || top;
    else if (text) at.append(text.replace(/&#(\d+);/g, (_, code) => String.fromCodePoint(code)));
    else {
      const looks = ['bold', 'italic'].filter((look) => given.includes(`: ${look}"`));
      const inner = el('span', { class: [/class="([^"]*)"/.exec(given)?.[1], ...looks].filter(Boolean).join(' ') });
      at.append(inner);
      at = inner;
    }
  }
  return top;
}

function preview() {
  const node = el('div', { class: 'name-preview', role: 'img', 'aria-label': 'How the name looks' });
  const root = node.attachShadow({ mode: 'open' });
  const sheet = new CSSStyleSheet();
  root.adoptedStyleSheets = [sheet];
  return { node, show({ markup, css }) {
    root.replaceChildren(drawn(markup));
    sheet.replaceSync(`span { display: inline-block; white-space: pre } .bold { font-weight: bold } .italic { font-style: italic }\n${forBrowser(css)}`);
  } };
}

function editor(p, kept) {
  const fixed = { account: p.id };
  const shown = preview();
  const problem = el('div', { 'aria-live': 'polite' });
  const edit = form({
    title: 'Save the style', method: 'account.name_style_set', fixed,
    fields: [
      { name: 'markup', label: 'HTML', type: 'long', optional: true, max: MARKUP_MAX, value: kept.markup, help: 'Only <span class="...">, <b> and <i>, and the text has to be the name. Empty for the name as it is.' },
      { name: 'css', label: 'CSS', type: 'long', optional: true, max: CSS_MAX, value: kept.css, help: 'Only classes. .name is the whole name.' },
    ],
    build: ({ markup = '', css = '' }) => ({ markup, css }),
    done: (r) => (r.plain ? `${p.name} has a plain name.` : r.online ? `${p.name} has the new style now.` : `${p.name} has the new style from the next login on.`),
    then: refresh,
  });
  if (!edit) return null;
  const [markup, css] = edit.querySelectorAll('textarea');

  let asked = 0;
  let wait = 0;
  const look = async () => {
    const mine = ++asked;
    const reply = await api('account.name_style_check', { ...fixed, markup: markup.value, css: css.value }, { quiet: true });
    if (mine !== asked) return;
    if (reply.ok) shown.show(reply.result);
    problem.replaceChildren(reply.ok ? '' : notice('refused', sentence(reply.error.message)));
  };
  const changed = () => { clearTimeout(wait); wait = setTimeout(look, WAIT); };
  for (const text of [markup, css]) text.addEventListener('input', changed);

  const colors = STYLES[1][2].map((value, i) => el('input', { type: 'color', value, 'aria-label': `Color ${i + 1}` }));
  const kind = el('select', { 'aria-label': 'Ready-made style' }, el('option', { value: '' }, 'Choose a style'), STYLES.map(([key, label]) => el('option', { value: key }, label)));
  const fill = () => {
    const style = made(kind.value, kept.name, colors.map((color) => color.value));
    markup.value = style.markup;
    css.value = style.css;
    edit.dirty = true;
    changed();
  };
  const choose = () => {
    const [, , usual] = STYLES.find(([key]) => key === kind.value) || ['', '', []];
    colors.forEach((color, i) => { color.hidden = i >= usual.length; if (usual[i]) color.value = usual[i]; });
    if (kind.value) fill();
  };
  kind.addEventListener('change', choose);
  for (const color of colors) color.addEventListener('input', fill);
  choose();
  look();

  return el('div', { class: 'name-style' }, shown.node, problem,
    el('div', { class: 'name-choices' }, kind, colors), edit,
    kept.markup || kept.css ? quick({
      title: 'Take the style off', method: 'account.name_style_set', fixed: { ...fixed, markup: '', css: '' },
      done: () => `${p.name} has a plain name.`, then: refresh,
    }) : null);
}

export function nameStyle(p) {
  return section({ title: 'Style of the name', text: 'Shows on their nameplate and character sheet, for everyone who plays with the New Dawn client.' },
    load(() => read('account.name_style', { account: p.id }), (kept) => (kept.name ? editor(p, kept) : notice('refused', 'They have no name yet.'))));
}
