// Keeps the bars of the community goals current while the page is seen.
'use strict';

async function look() {
  if (document.hidden) return;
  const answer = await fetch('/goals').catch(() => null);
  if (!answer?.ok) return;
  const now = new DOMParser().parseFromString(await answer.text(), 'text/html');
  for (const goal of document.querySelectorAll('.goals > li')) {
    const next = now.getElementById(goal.id);
    if (!next) continue;
    goal.querySelector('.sum').textContent = next.querySelector('.sum').textContent;
    const bar = goal.querySelector('.bar');
    const percent = next.querySelector('.bar').getAttribute('aria-valuenow');
    bar.setAttribute('aria-valuenow', percent);
    bar.firstElementChild.style.width = `${percent}%`;
  }
}

setInterval(look, 30000);
