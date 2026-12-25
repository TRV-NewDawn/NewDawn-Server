// Lines over time, drawn as SVG, each with its numbers as a table.
import { el, newId, number, table } from './ui.js';

const HEIGHT = 190;
const TOP = 12;
const FOOT = 26;
const SVG = 'http://www.w3.org/2000/svg';

export function svg(tag, attrs = {}, ...children) {
  const node = document.createElementNS(SVG, tag);
  for (const [key, value] of Object.entries(attrs)) node.setAttribute(key, value);
  node.append(...children);
  return node;
}

// Three or four round steps that hold `most`.
function ladder(most, whole) {
  const rough = most / 3;
  const ten = 10 ** Math.floor(Math.log10(rough));
  let step = [1, 2, 2.5, 5, 10].map((n) => n * ten).find((n) => n >= rough);
  if (whole) step = Math.max(1, Math.ceil(step));
  const rungs = [];
  for (let at = 0; at < most + step; at += step) rungs.push(Number(at.toPrecision(6)));
  return rungs;
}

const short = (n) => (Math.abs(n) < 10000 ? number(n, 2) : Number(n).toLocaleString('en-GB', { notation: 'compact', maximumFractionDigits: 1 }).toUpperCase());

const day = { day: 'numeric', month: 'short' };
const clock = { hour: '2-digit', minute: '2-digit' };

// How a step's start reads, on the axis and in full. Whole days are the server's, in UTC.
function reading(step) {
  if (step >= 86400) return [(at) => at.toLocaleDateString('en-GB', { ...day, timeZone: 'UTC' }), (at) => at.toLocaleDateString('en-GB', { ...day, year: 'numeric', timeZone: 'UTC' })];
  return [(at) => at.toLocaleString('en-GB', step < 3600 ? clock : day), (at) => at.toLocaleString('en-GB', { ...day, ...clock })];
}

// {title, text, step (seconds), points: [{at, values: [number or null, ...]}, ...], series: [name, ...], unit, digits,
// none}. A step without a point, or without a value, leaves a gap.
export function chart({ title, text, step, points, series, unit = '', digits = 0, none = 'Nothing is kept from this time yet.' }) {
  const id = newId('chart');
  const head = [el('h3', { id }, title), text ? el('p', { class: 'hint' }, text) : null];
  const known = points.filter((p) => p.values.some((v) => v !== null && v !== undefined));
  if (!known.length) return el('figure', { class: 'chart', 'aria-labelledby': id }, head, el('p', { class: 'none' }, none));
  const said = (v) => (v === null || v === undefined ? 'not known' : `${number(v, digits)}${unit}`);
  const [axis, full] = reading(step);
  const times = known.map((p) => new Date(p.at).getTime());
  const top = Math.max(...known.flatMap((p) => p.values.map((v) => v || 0)));
  const rungs = ladder(top || 1, !digits);
  const key = (i) => svg('svg', { class: `key s${i}`, width: 22, height: 10, 'aria-hidden': 'true' }, svg('path', { d: 'M1 5H21' }));

  const time = el('span', { class: 'chart-time' });
  const cells = series.map(() => el('strong'));
  const readout = el('p', { class: 'chart-read' }, time, series.map((name, i) => el('span', { class: 'chart-value' }, series.length > 1 ? key(i) : null, cells[i], el('span', {}, name))));
  const live = el('span', { class: 'unseen', 'aria-live': 'polite' });
  const peak = series.map((name, i) => `${name}: at most ${said(Math.max(...known.map((p) => p.values[i] || 0)))}, last ${said(known.at(-1).values[i])}`).join('. ');
  const plot = el('div', { class: 'plot', tabindex: '0', role: 'img', 'aria-label': `${title}. ${peak}. The arrow keys read it step by step.` });

  let at = known.length - 1;
  let place = () => {};
  const show = (index, speak) => {
    at = Math.max(0, Math.min(known.length - 1, index));
    const label = full(new Date(times[at]));
    time.textContent = label;
    known[at].values.forEach((v, i) => { cells[i].textContent = said(v); });
    if (speak) live.textContent = `${label}: ${series.map((name, i) => `${name} ${said(known[at].values[i])}`).join(', ')}`;
    place();
  };

  const draw = () => {
    const width = Math.floor(plot.clientWidth);
    if (!width) return;
    const left = Math.max(...rungs.map((n) => short(n).length + unit.length)) * 7.5 + 12;
    const [first, last] = [times[0], times.at(-1)];
    const x = (t) => (last === first ? (left + width) / 2 : left + ((t - first) / (last - first)) * (width - left - 10));
    const y = (v) => TOP + (1 - v / rungs.at(-1)) * (HEIGHT - TOP - FOOT);
    const root = svg('svg', { width, height: HEIGHT, viewBox: `0 0 ${width} ${HEIGHT}`, 'aria-hidden': 'true' });
    for (const n of rungs) {
      root.append(svg('path', { class: n ? 'grid' : 'grid base', d: `M${left} ${y(n)}H${width - 4}` }));
      root.append(svg('text', { x: left - 8, y: y(n) + 4, 'text-anchor': 'end' }, `${short(n)}${unit}`));
    }
    const marks = Math.min(known.length, Math.max(2, Math.floor((width - left) / 95)));
    let ended = -Infinity;
    let before = '';
    for (let i = 0; i < marks; i += 1) {
      const t = times[Math.round((i * (known.length - 1)) / Math.max(1, marks - 1))];
      const label = axis(new Date(t));
      const half = label.length * 3.6;
      const middle = Math.min(Math.max(x(t), left + half), width - half);
      if (label !== before && middle - half > ended + 8) {
        root.append(svg('text', { x: middle, y: HEIGHT - 6, 'text-anchor': 'middle' }, label));
        ended = middle + half;
        before = label;
      }
    }
    series.forEach((_, i) => {
      let path = '';
      let run = [];
      const end = () => {
        if (run.length === 1) root.append(svg('circle', { class: `dot s${i}`, cx: run[0][0], cy: run[0][1], r: 3 }));
        else if (run.length) path += `M${run.map((p) => p.map((n) => n.toFixed(1)).join(' ')).join('L')}`;
        run = [];
      };
      known.forEach((p, n) => {
        if (n && times[n] - times[n - 1] > step * 1500) end();
        if (p.values[i] === null || p.values[i] === undefined) end();
        else run.push([x(times[n]), y(p.values[i])]);
      });
      end();
      if (path) root.append(svg('path', { class: `line s${i}`, d: path }));
    });
    const hair = svg('path', { class: 'hair' });
    const dots = series.map((_, i) => svg('circle', { class: `dot at s${i}`, r: 4.5 }));
    root.append(hair, ...dots);
    place = () => {
      const across = x(times[at]);
      hair.setAttribute('d', `M${across} ${TOP}V${HEIGHT - FOOT}`);
      dots.forEach((dot, i) => {
        const v = known[at].values[i];
        dot.setAttribute('visibility', v === null || v === undefined ? 'hidden' : 'visible');
        dot.setAttribute('cx', across);
        dot.setAttribute('cy', y(v || 0));
      });
    };
    place();
    plot.onpointermove = plot.onpointerdown = (event) => {
      const t = first + ((event.clientX - root.getBoundingClientRect().left - left) / (width - left - 10)) * (last - first);
      let near = 0;
      times.forEach((other, i) => { if (Math.abs(other - t) < Math.abs(times[near] - t)) near = i; });
      show(near);
    };
    plot.replaceChildren(root);
  };
  plot.addEventListener('pointerleave', () => show(known.length - 1));
  plot.addEventListener('keydown', (event) => {
    const to = { ArrowLeft: at - 1, ArrowRight: at + 1, Home: 0, End: known.length - 1 }[event.key];
    if (to === undefined) return;
    event.preventDefault();
    show(to, true);
  });
  show(at);
  new ResizeObserver(draw).observe(plot);

  const asTable = el('details', { class: 'more' }, el('summary', {}, 'As a table'));
  asTable.addEventListener('toggle', () => {
    if (asTable.open && !asTable.querySelector('.table')) {
      asTable.append(table({
        rows: [...known].reverse(), more: 15, filter: true, caption: title,
        columns: [{ title: step >= 86400 ? 'Day' : 'From', main: true, value: (p) => full(new Date(p.at)), raw: (p) => new Date(p.at) },
          ...series.map((name, i) => ({ title: name, end: true, value: (p) => said(p.values[i]), raw: (p) => p.values[i], unit: unit.trim() || undefined }))],
      }));
    }
  });
  return el('figure', { class: 'chart', 'aria-labelledby': id }, head, readout, plot, live, asTable);
}
