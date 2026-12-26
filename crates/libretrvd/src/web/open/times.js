// Shows the page's times in the visitor's own time zone and counts down to the ones that come again.
'use strict';

const words = JSON.parse(document.currentScript.dataset.words);
const { lang } = document.documentElement;
const format = new Intl.DateTimeFormat(lang === 'en' ? 'en-GB' : `${lang}-u-ca-gregory`, { dateStyle: 'long', timeStyle: 'short' });
const zone = format.resolvedOptions().timeZone;
const many = new Intl.PluralRules(lang);
const fill = (text, values) => text.replace(/\{(\w+)\}/g, (_, name) => values[name]);
const two = (n) => String(n).padStart(2, '0');

// The form of `text` for `n` of the ones that | parts.
function formOf(text, n) {
  const forms = text.split('|');
  return forms[{ one: 0, few: 1 }[many.select(n)] ?? forms.length - 1] ?? forms.at(-1);
}

function show(time) {
  const at = format.format(new Date(time.dateTime));
  if (time.classList.contains('at')) time.textContent = at;
  else if (time.title) time.title = at;
}

function count() {
  for (const time of document.querySelectorAll('time.left')) {
    const every = Number(time.dataset.every);
    let at = Date.parse(time.dateTime);
    if (at <= Date.now()) {
      while (at <= Date.now()) at += every;
      for (const next of time.closest('.reset').querySelectorAll('time')) {
        next.dateTime = new Date(at).toISOString();
        show(next);
      }
    }
    const left = Math.ceil((at - Date.now()) / 1000);
    const days = Math.floor(left / 86400);
    const clock = `${two(Math.floor(left / 3600) % 24)}:${two(Math.floor(left / 60) % 60)}:${two(left % 60)}`;
    time.textContent = days ? fill(formOf(words.days, days), { count: days, clock }) : clock;
  }
}

document.querySelectorAll('time[datetime]').forEach(show);
for (const note of document.querySelectorAll('.zone')) {
  note.textContent = zone ? fill(words.zone, { zone }) : words.no_zone;
}
if (document.querySelector('time.left')) {
  count();
  setInterval(count, 1000);
}
