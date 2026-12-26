(() => {
  const main = document.querySelector('main');
  const words = JSON.parse(main.dataset.words);
  const { lang } = document.documentElement;
  const many = new Intl.PluralRules(lang);
  let ahead = 0;
  let clocks = [];

  const el = (tag, ...children) => {
    const node = document.createElement(tag);
    node.append(...children);
    return node;
  };
  const number = (n) => n.toLocaleString(lang === 'en' ? 'en-US' : lang);
  const fill = (text, values) => text.replace(/\{(\w+)\}/g, (_, name) => values[name]);
  const two = (n) => String(n).padStart(2, '0');

  function until(ms) {
    const s = Math.max(0, Math.ceil(ms / 1000));
    if (s < 3600) return `${Math.floor(s / 60)}:${two(s % 60)}`;
    const [days, hours, minutes] = [Math.floor(s / 86400), Math.floor(s / 3600) % 24, Math.floor(s / 60) % 60];
    return days ? fill(words.days_left, { days, hours }) : fill(words.hours_left, { hours, minutes: two(minutes) });
  }

  function since(ms) {
    const minutes = Math.max(0, Math.floor(ms / 60000));
    if (minutes < 1) return words.just_now;
    return minutes < 60 ? fill(words.minutes_ago, { minutes }) : fill(words.hours_ago, { hours: Math.floor(minutes / 60) });
  }

  // The form of `text` for `n` of the ones that | parts.
  function formOf(text, n) {
    const forms = text.split('|');
    return forms[{ one: 0, few: 1 }[many.select(n)] ?? forms.length - 1] ?? forms.at(-1);
  }

  function timer({ what, name, contests }) {
    if (contests) return fill(formOf(words[`${what}_contests`], contests), { count: contests });
    return fill(words[what], { name });
  }

  function tick() {
    const now = Date.now() + ahead;
    for (const [node, at, say] of clocks) {
      const text = say === until ? until(at - now) : since(now - at);
      if (node.textContent !== text) node.textContent = text;
    }
  }

  const row = (text, at, say) => {
    const clock = el('span');
    clocks.push([clock, at, say]);
    return el('li', el('span', text), clock);
  };

  function show(what) {
    document.body.className = `${what.dark ? 'dark' : 'light'} ${what.size}`;
    clocks = [];
    const parts = [];
    const facts = [[words.mastery, what.mastery], [words.power_rank, what.power_rank]].filter(([, n]) => typeof n === 'number');
    if (facts.length) {
      const node = el('div', ...facts.map(([name, n]) => el('p', el('span', name), el('b', number(n)))));
      node.className = 'facts';
      parts.push(node);
    }
    if (what.drops && what.drops.length) {
      parts.push(el('section', el('h1', words.drops), el('ul', ...what.drops.map(({ item, at }) => row(item, at, since)))));
    }
    if (what.timers) parts.push(el('ul', ...what.timers.map((one) => row(timer(one), one.at, until))));
    main.replaceChildren(...parts);
    tick();
  }

  function listen() {
    const stream = new EventSource(main.dataset.live);
    const over = () => {
      stream.close();
      clocks = [];
      main.replaceChildren();
      setTimeout(listen, 60000);
    };
    stream.addEventListener('clock', (event) => { ahead = JSON.parse(event.data) - Date.now(); });
    stream.addEventListener('show', (event) => show(JSON.parse(event.data)));
    stream.addEventListener('end', over);
    stream.addEventListener('error', () => { if (stream.readyState === EventSource.CLOSED) over(); });
  }

  setInterval(tick, 1000);
  listen();
})();
