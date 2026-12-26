// The history of one chat, for the side panel and the References view: every tool call and message, newest
// first, a page at a time. The texts come from logs, so they are only ever set as plain text.
window.HistoryView = (() => {
  const { el, put, set, mark, sync } = Dash;
  document.head.append(Object.assign(document.createElement('style'), { textContent: `
  .history .bar { display: flex; flex-wrap: wrap; align-items: center; gap: 0.3rem; margin: 0.3rem 0; color: var(--muted); font-size: 0.89rem; }
  .history .bar p { flex: 1 1 9rem; margin: 0; max-height: none; }
  .history .bar .btn[aria-disabled="true"] { opacity: 0.45; cursor: default; }
  .history li + li { border-top: 1px solid var(--line); }
  .step { display: flex; align-items: center; gap: 0.5rem; width: 100%; min-height: 1.95rem; padding: 0.2rem 0.2rem; border-radius: 4px; }
  .step .slot { flex: none; width: 1rem; color: var(--muted); }
  .step .mark { width: 0.95rem; height: 0.95rem; }
  .step b { flex: 0 1 auto; max-width: 40%; font-weight: 600; }
  .step .what { flex: 1; min-width: 0; color: var(--muted); }
  .step.said .what { color: var(--text); }
  .step .how, .step time { flex: none; color: var(--muted); font-size: 0.89rem; }
  .step.running .how, .step.running .slot { color: var(--accent); }
  .step.failed .how, .step.failed .slot { color: var(--danger); }
  .step[aria-expanded="true"] { background: var(--tint); }
  .step-more { padding: 0.3rem 0.2rem 0.7rem 1.7rem; font-size: 0.93rem; }
  .step-more p { margin: 0; max-height: none; color: var(--muted); }
  .step-more h4 { margin-top: 0.4rem; font-size: 0.89rem; font-weight: 600; }
  .step-more pre { margin: 0.2rem 0 0; padding: 0.5rem 0.6rem; max-height: 16rem; overflow: auto; border: 1px solid var(--line); border-radius: 6px; background: var(--bg); font: 0.86rem/1.45 var(--mono); white-space: pre-wrap; overflow-wrap: anywhere; }
  @media (hover: hover) and (pointer: fine) { .step:hover { background: var(--tint); } }
  @media (pointer: coarse) { .step { min-height: 44px; } }
` }));

  const WORDS = { ok: 'Done', failed: 'Failed', running: 'Running', waiting: 'Waiting for you', quiet: 'No result yet', none: 'No result' };
  const MARKS = { ok: 'done', failed: 'close', running: 'running', waiting: 'waiting', quiet: 'unknown', none: 'unknown' };
  const REREAD_MS = 3000; // a chat that works is read again with each poll of the page

  const date = (t) => { const d = new Date(t || NaN); return isNaN(d) ? null : d; };
  const day = (d) => d.toLocaleDateString('en-GB', { day: 'numeric', month: 'short' });
  const clock = (d) => d.toLocaleTimeString('en-GB');
  const isToday = (d) => d.toDateString() === new Date().toDateString();
  function took(from, to) {
    const ms = to - from;
    if (!(ms >= 0)) return '';
    if (ms < 1000) return `${ms} ms`;
    const s = Math.round(ms / 1000);
    return s < 60 ? `${s}s` : s < 3600 ? `${Math.floor(s / 60)}m ${s % 60}s` : `${Math.floor(s / 3600)}h ${Math.floor(s / 60) % 60}m`;
  }

  // agent: the id of a sub-agent, or null for the main chat. ids: the start of the test ids.
  // update(session, live) reads it again when the session changed, or while the chat works.
  function make(agent, ids) {
    const node = el('div', 'history'), bar = el('div', 'bar'), where = el('p', 'num'), list = el('ul'), note = el('p', 'empty');
    let session = null, stamp = '', readAt = 0, asked = 0;
    let steps = [], more = false, total = null;
    const pages = []; // for each newer page: the step that it began after, '' for the newest
    let before = '', offset = 0;
    const offsets = [];
    const opened = new Map(); // by step: { status, detail } of the open ones

    const button = (text, id, act) => {
      const b = el('button', 'btn quiet', text);
      b.type = 'button';
      b.dataset.testId = `${ids}-${id}`;
      b.onclick = () => { if (b.getAttribute('aria-disabled') !== 'true') act(); };
      bar.append(b);
      return b;
    };
    bar.append(where);
    const newest = button('Newest', 'newest', () => { pages.length = offsets.length = 0; go('', 0); });
    const newer = button('Newer', 'newer', () => go(pages.pop(), offsets.pop()));
    const older = button('Older', 'older', () => { pages.push(before); offsets.push(offset); go(steps.at(-1).id, offset + steps.length); });
    note.setAttribute('role', 'status');
    put(note, 'Loading…');
    bar.hidden = true;
    node.append(bar, list, note);

    function go(to, at) {
      before = to;
      offset = at;
      opened.clear();
      read();
    }
    const address = (more) => `/api/history?${new URLSearchParams({ session: session.id, ...(agent && { agent }), ...more })}`;
    async function ask(more) {
      const res = await fetch(address(more));
      if (!res.ok) throw new Error(res.status);
      return res.json();
    }

    async function read() {
      const mine = ++asked;
      readAt = Date.now();
      // What the user reads stays, however many new steps come in above it.
      const held = steps.length && (steps.some((s) => opened.has(s.id)) || list.contains(document.activeElement));
      try {
        const page = await ask({ ...(before && { before }), ...(held && { through: steps.at(-1).id }) });
        if (mine !== asked) return;
        ({ steps, more, total } = page);
        put(note, steps.length ? '' : 'No tool calls or messages.');
        draw();
      } catch (e) {
        if (mine !== asked) return;
        stamp = ''; // the next poll tries again
        put(note, `Could not read the history (${e.message}). Retrying.`);
      }
    }

    async function toggle(step) {
      if (opened.delete(step.id)) return draw();
      opened.set(step.id, {});
      draw();
    }
    // Asked for when the row opens, and again when the call gets its result.
    async function detail(step) {
      const mine = opened.get(step.id);
      if (mine.status === step.status) return;
      mine.status = step.status;
      try {
        mine.detail = await ask({ step: step.id });
        mine.error = '';
      } catch (e) {
        mine.status = null;
        mine.error = `Could not read this step (${e.message}).`;
      }
      if (opened.get(step.id) === mine) draw(false);
    }

    function fill(box, step) {
      const { detail, error } = opened.get(step.id), at = date(step.at), end = date(step.end), length = at && end ? took(at, end) : '';
      const [facts, ...parts] = box.children;
      put(facts, error || [at && `${day(at)} ${clock(at)}`, step.tool && WORDS[step.status], length && `took ${length}`].filter(Boolean).join(' · '));
      const texts = !detail ? ['', ''] : [detail.input, step.tool || detail.output ? detail.output : ''];
      parts.forEach((part, i) => {
        part.hidden = !texts[i];
        part.firstChild.hidden = !step.tool;
        put(part.lastChild, texts[i]);
      });
    }

    function draw(ask = true) {
      const first = !before;
      bar.hidden = !steps.length && first;
      put(where, steps.length ? `${(offset + 1).toLocaleString('en-US')} to ${(offset + steps.length).toLocaleString('en-US')}${total === null ? '' : ` of ${total.toLocaleString('en-US')}`}, newest first` : '');
      newest.hidden = newer.hidden = older.hidden = first && !more;
      set(newest, { 'aria-disabled': first });
      set(newer, { 'aria-disabled': first });
      set(older, { 'aria-disabled': !more });
      sync(list, steps, (s) => s.id, (s) => {
        const li = el('li'), row = el('button', 'step');
        row.type = 'button';
        row.dataset.testId = `${ids}-step-${s.id}`;
        row.append(el('span', 'slot'), el('b', 'cut'), el('span', 'what cut'), el('span', 'how'), el('time', 'num'));
        li.append(row);
        return li;
      }, (li, s) => {
        const row = li.firstChild, [slot, tool, what, how, time] = row.children, on = opened.has(s.id), at = date(s.at);
        row.className = `step ${s.tool ? s.status : 'said'}`;
        row.onclick = () => toggle(s);
        set(row, { 'aria-expanded': on });
        mark(slot, MARKS[s.status] ?? '');
        put(tool, s.tool ?? 'Message');
        put(what, s.text);
        put(how, s.tool ? WORDS[s.status] ?? '' : '');
        how.classList.toggle('sr', s.status === 'ok'); // the normal case: seen by its icon only
        put(time, at ? (isToday(at) ? clock(at) : `${day(at)} ${clock(at).slice(0, 5)}`) : '');
        if (!on) return li.children[1]?.remove();
        if (!li.children[1]) {
          const box = el('div', 'step-more');
          box.append(el('p', 'num'), ...['Input', 'Output'].map((name) => {
            const part = el('div'), text = el('pre');
            set(text, { tabindex: 0, role: 'region', 'aria-label': s.tool ? name : 'Message' });
            part.append(el('h4', '', name), text);
            return part;
          }));
          li.append(box);
        }
        fill(li.children[1], s);
        if (ask) detail(s);
      });
    }

    function update(s, live) {
      session = s;
      const now = `${s.lastActivity} ${s.status} ${live}`;
      // Older pages do not change, but for a call that still runs.
      if (before && !steps.some((x) => ['running', 'waiting', 'quiet'].includes(x.status)) && stamp) return;
      if (now === stamp && !(live && Date.now() - readAt >= REREAD_MS)) return;
      stamp = now;
      read();
    }
    return { node, update };
  }

  return { make };
})();
