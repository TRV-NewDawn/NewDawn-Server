// Says under the sign-up form's names whether they are free, and offers others when not.
'use strict';

const WAIT = 400;
const words = JSON.parse(document.currentScript.dataset.words);

function watch(input) {
  const field = input.closest('.field');
  const line = document.createElement('div');
  line.className = 'free';
  line.setAttribute('role', 'status');
  field.append(line);
  let timer;
  let asked = 0;

  const show = (text, taken, others) => {
    line.classList.toggle('taken', taken);
    line.replaceChildren(text);
    if (!others.length) return;
    const list = document.createElement('div');
    list.className = 'others';
    list.append(words.others, ' ');
    for (const name of others) {
      const pick = document.createElement('button');
      pick.type = 'button';
      pick.className = 'quiet';
      pick.textContent = name;
      pick.addEventListener('click', () => {
        input.value = name;
        input.focus();
        ask();
      });
      list.append(pick);
    }
    line.append(list);
  };

  async function ask() {
    const mine = ++asked;
    const typed = input.value.trim();
    if (typed.length < 3) return;
    try {
      const answer = await fetch('/join/free', {
        method: 'POST',
        body: new URLSearchParams({ [input.name]: typed }),
      });
      if (!answer.ok || mine !== asked) return;
      const { why, others } = await answer.json();
      if (mine === asked) show(why ?? words.free.replace('{name}', () => typed), why !== null, others);
    } catch {
      // The form says it when it is sent.
    }
  }

  input.addEventListener('input', () => {
    clearTimeout(timer);
    asked += 1;
    line.replaceChildren();
    input.removeAttribute('aria-invalid');
    field.querySelector('.error')?.remove();
    timer = setTimeout(ask, WAIT);
  });
}

for (const id of ['signup-name', 'signup-login']) {
  const input = document.getElementById(id);
  if (input) watch(input);
}
