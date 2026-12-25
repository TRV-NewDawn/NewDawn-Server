// Shows the page's times in the visitor's own time zone and counts down to the ones that come again.
'use strict';

const format = new Intl.DateTimeFormat('en-GB', { dateStyle: 'long', timeStyle: 'short' });
const zone = format.resolvedOptions().timeZone;
const two = (n) => String(n).padStart(2, '0');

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
    time.textContent = days ? `${days} ${days === 1 ? 'day' : 'days'} ${clock}` : clock;
  }
}

document.querySelectorAll('time[datetime]').forEach(show);
for (const note of document.querySelectorAll('.zone')) {
  note.textContent = zone ? `Times are in your own time zone, ${zone}.` : 'Times are in your own time zone.';
}
if (document.querySelector('time.left')) {
  count();
  setInterval(count, 1000);
}
