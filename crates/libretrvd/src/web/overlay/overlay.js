(() => {
  const main = document.querySelector('main');
  let ahead = 0;
  let clocks = [];

  const el = (tag, ...children) => {
    const node = document.createElement(tag);
    node.append(...children);
    return node;
  };
  const number = (n) => n.toLocaleString('en-US');
  const two = (n) => String(n).padStart(2, '0');

  function until(ms) {
    const s = Math.max(0, Math.ceil(ms / 1000));
    if (s < 3600) return `${Math.floor(s / 60)}:${two(s % 60)}`;
    const [days, hours, minutes] = [Math.floor(s / 86400), Math.floor(s / 3600) % 24, Math.floor(s / 60) % 60];
    return days ? `${days} d ${hours} h` : `${hours} h ${two(minutes)} min`;
  }

  function since(ms) {
    const minutes = Math.max(0, Math.floor(ms / 60000));
    if (minutes < 1) return 'just now';
    return minutes < 60 ? `${minutes} min ago` : `${Math.floor(minutes / 60)} h ago`;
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
    const facts = [['Mastery', what.mastery], ['Power rank', what.power_rank]].filter(([, n]) => typeof n === 'number');
    if (facts.length) {
      const node = el('div', ...facts.map(([name, n]) => el('p', el('span', name), el('b', number(n)))));
      node.className = 'facts';
      parts.push(node);
    }
    if (what.drops && what.drops.length) {
      parts.push(el('section', el('h1', 'Rare drops'), el('ul', ...what.drops.map(({ item, at }) => row(item, at, since)))));
    }
    if (what.timers) parts.push(el('ul', ...what.timers.map(({ name, at }) => row(name, at, until))));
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
