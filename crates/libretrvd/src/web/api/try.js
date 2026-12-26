// Sends what the form of the API's page asks for, and keeps the examples under it to that address.
'use strict';

const LONGEST = 20000;

const form = document.getElementById('try-form');
const words = JSON.parse(form.dataset.words);
const many = new Intl.PluralRules(document.documentElement.lang);
const fill = (text, values) => text.replace(/\{(\w+)\}/g, (_, name) => values[name]);
const pick = form.elements.path;
const rest = document.getElementById('try-fields');
const line = document.getElementById('try-line');
const answer = document.getElementById('try-answer');
const examples = [...document.querySelectorAll('#try pre[data-example] code')].map((node) => ({ node, text: node.textContent }));
const base = form.dataset.base;
const first = form.dataset.first;

// An apostrophe would end the text of an example.
const encode = (value) => encodeURIComponent(value).replace(/[!'()*]/g, (c) => `%${c.charCodeAt(0).toString(16).toUpperCase()}`);

// The form of `text` for `n` of the ones that | parts.
function formOf(text, n) {
  const forms = text.split('|');
  return forms[{ one: 0, few: 1 }[many.select(n)] ?? forms.length - 1] ?? forms.at(-1);
}

function fields() {
  const { fields: wanted } = pick.selectedOptions[0].dataset;
  rest.replaceChildren(...JSON.parse(wanted).map(({ name, needed, choices, about }) => {
    const field = document.createElement('div');
    field.className = 'field';
    const label = document.createElement('label');
    label.htmlFor = `try-${name}`;
    label.textContent = needed ? name : fill(words.optional, { name });
    const input = document.createElement(choices ? 'select' : 'input');
    if (choices) input.append(new Option('', ''), ...choices.map((choice) => new Option(choice, choice)));
    else input.autocomplete = 'off';
    input.id = `try-${name}`;
    input.name = `field ${name}`;
    input.required = needed;
    field.append(label, input);
    if (about) {
      const hint = document.createElement('p');
      hint.className = 'hint';
      hint.id = `try-${name}-hint`;
      hint.textContent = about;
      input.setAttribute('aria-describedby', hint.id);
      field.append(hint);
    }
    return field;
  }));
}

function address() {
  let path = pick.value;
  const query = [];
  for (const input of rest.querySelectorAll('input, select')) {
    const name = input.name.slice('field '.length);
    const value = input.value.trim();
    if (path.includes(`{${name}}`)) path = path.replace(`{${name}}`, () => (value ? encode(value) : name.toUpperCase()));
    else if (value) query.push(`${encode(name)}=${encode(value)}`);
  }
  return query.length ? `${path}?${query.join('&')}` : path;
}

function show() {
  const now = address();
  for (const { node, text } of examples) node.textContent = text.split(base + first).join(base + now);
}

async function send() {
  const path = address();
  line.textContent = words.asking;
  answer.hidden = true;
  try {
    const got = await fetch(path, { credentials: 'omit', redirect: 'error' });
    const text = await got.text();
    let shown = text;
    try { shown = JSON.stringify(JSON.parse(text), null, 2); } catch { /* It is shown as it came. */ }
    const wait = got.headers.get('Retry-After');
    const said = [fill(got.ok ? words.good : words.refused, { status: got.status })];
    if (wait) said.push(fill(formOf(words.wait, Number(wait)), { count: wait }));
    line.textContent = said.join(' ');
    answer.textContent = shown.length > LONGEST ? `${shown.slice(0, LONGEST)}\n${words.cut}` : shown;
    answer.hidden = false;
  } catch {
    line.textContent = words.none;
  }
}

pick.addEventListener('change', () => { fields(); show(); });
rest.addEventListener('input', show);
form.addEventListener('submit', (event) => { event.preventDefault(); send(); });
fields();
show();
form.hidden = false;
