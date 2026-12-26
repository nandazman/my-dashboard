// The References view of an open session: every file, screenshot, page and localhost address from the
// main chat and the sub-agents, the skills they used and their tokens. The server builds the list; an
// item is asked for by its place and id only.
window.RefsView = (() => {
  const { $, el, put, set, count, icon, sync, toast } = Dash;
  document.head.append(Object.assign(document.createElement('style'), { textContent: `
  .refs { border-top: 1px solid var(--line); padding-top: 0.9rem; }
  .refs h3 { font-size: 1.07rem; font-weight: 600; }
  .refs h3 span { color: var(--muted); font-weight: 400; }
  .refs .bar { display: flex; flex-wrap: wrap; align-items: center; gap: 0.5rem; margin: 0.6rem 0 0.4rem; }
  .refs .toggle { flex-wrap: wrap; }
  .refs .toggle button { display: inline-flex; align-items: center; gap: 0.35rem; }
  .refs .toggle small { font-size: 0.86rem; }
  .refs input[type="search"], .refs select { height: 2.15rem; min-width: 0; padding: 0 0.6rem; border: 1px solid var(--done); border-radius: 6px; background-color: var(--surface); color: var(--text); font: inherit; }
  .refs input[type="search"] { flex: 1 1 12rem; }
  .refs select { flex: 0 1 17rem; }
  .refs label { display: inline-flex; align-items: center; gap: 0.35rem; min-height: 2.15rem; color: var(--muted); }
  .ref { display: grid; grid-template-columns: 4.5rem minmax(0, 1fr) auto; grid-template-areas: "thumb name acts" "thumb who acts" "view view view"; gap: 0.15rem 0.8rem; align-content: start; padding: 0.6rem 0; content-visibility: auto; contain-intrinsic-size: auto 6rem; }
  .ref-list > li + li { border-top: 1px solid var(--line); }
  .thumb { grid-area: thumb; width: 4.5rem; height: 3.25rem; display: grid; place-items: center; overflow: hidden; border: 1px solid var(--line); border-radius: 6px; background: var(--bg); color: var(--muted); font: 0.79rem var(--mono); }
  .thumb img { width: 100%; height: 100%; object-fit: cover; object-position: top left; }
  .ref .name { grid-area: name; min-width: 0; }
  .ref .name b { font-weight: 600; overflow-wrap: anywhere; }
  .ref .name > span { display: block; color: var(--muted); font: 0.89rem var(--mono); overflow-wrap: anywhere; }
  .ref .name .when { font: 0.89rem system-ui, sans-serif; }
  .ref .name .note { font: 0.89rem system-ui, sans-serif; }
  .ref .name .gone { font: 600 0.89rem system-ui, sans-serif; color: var(--warn); }
  .ref.missing .name b { color: var(--muted); text-decoration: line-through; }
  .ref.missing .thumb { border-style: dashed; border-color: var(--warn); color: var(--warn); }
  .ref .acts { grid-area: acts; display: flex; flex-wrap: wrap; justify-content: flex-end; align-content: flex-start; gap: 0.2rem; margin: 0; }
  .who { grid-area: who; min-width: 0; font-size: 0.93rem; }
  .who li { margin-top: 0.25rem; overflow-wrap: anywhere; }
  .who .by { font-weight: 600; }
  .who button.by { color: var(--accent); text-align: left; text-decoration: underline; text-underline-offset: 3px; }
  .who .did { color: var(--muted); }
  .who q { display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 2; overflow: hidden; max-width: 88ch; padding-left: 0.6rem; border-left: 2px solid var(--line); quotes: none; }
  .who details { margin-top: 0.25rem; }
  /* In the side panel, which is as narrow as a small window. */
  .refs.own { padding: 0; border: 0; container-type: inline-size; }
  /* An image at its own size, or smaller so that all of it fits the window. */
  .shot { --edge: 32px; width: min-content; min-width: min(20rem, calc(100vw - var(--edge))); max-width: calc(100vw - var(--edge)); max-height: calc(100dvh - var(--edge)); padding: 0; overflow: hidden; border: 1px solid var(--line); border-radius: 11px; background: var(--surface); color: var(--text); box-shadow: 0 24px 64px #0004; }
  .shot::backdrop { background: #0009; }
  .shot header { display: flex; align-items: center; gap: 0.5rem; height: 3.5rem; padding: 0 0.6rem 0 1rem; }
  /* No width of its own, so that a long name does not make the dialog wider than its image. */
  .shot h2 { flex: 1; width: 0; font-size: 1rem; font-weight: 600; }
  .shot > div { padding: 0 1rem 1rem; }
  .shot img { display: block; width: auto; height: auto; max-width: calc(100vw - var(--edge) - 2rem - 2px); max-height: calc(100dvh - var(--edge) - 4.5rem - 2px); margin: 0 auto; background: #fff; }
  /* An SVG without a size of its own. */
  .shot img.free { width: 60rem; object-fit: contain; }
  .ref .preview { grid-area: view; margin: 0.5rem 0 0; }
  .refs .more { display: flex; flex-wrap: wrap; gap: 0.4rem; margin-top: 0.6rem; }
  @container (max-width: 760px) {
    .ref { grid-template-columns: 4.5rem minmax(0, 1fr); grid-template-areas: "thumb name" "who who" "acts acts" "view view"; }
    .ref .acts { justify-content: flex-start; margin-top: 0.25rem; }
    .refs select, .refs input[type="search"] { flex: 1 1 100%; }
  }
  .refs .held { margin-bottom: 0.6rem; }
  .refs > details { margin: 0 0 0.9rem; }
  .refs > details > summary { width: fit-content; max-width: 100%; color: var(--text); font-size: 1.07rem; font-weight: 600; }
  .refs > details > summary span { color: var(--muted); font-weight: 400; }
  .skills > li { padding: 0.45rem 0; overflow-wrap: anywhere; }
  .skills > li + li { border-top: 1px solid var(--line); }
  .usage-box { margin-top: 0.4rem; overflow-x: auto; }
  .usage { border-collapse: collapse; font-size: 0.89rem; }
  .usage th, .usage td { padding: 0.25rem 0.55rem; border-bottom: 1px solid var(--line); text-align: right; white-space: nowrap; font-weight: 400; vertical-align: top; }
  .usage thead th { color: var(--muted); }
  .usage thead th:first-child { text-align: left; }
  .usage tbody th { min-width: 8rem; max-width: 16rem; text-align: left; white-space: normal; overflow-wrap: anywhere; }
  .usage th:first-child { padding-left: 0; }
  .usage tr.sum > * { font-weight: 600; }
  .usage tr.sub th { padding-left: 0.9rem; }
  .usage button.by { color: var(--accent); text-align: left; text-decoration: underline; text-underline-offset: 3px; }
  @media (pointer: coarse) { .refs input[type="search"], .refs select, .refs label, .who button.by, .who summary, .usage button.by, .refs > details > summary { min-height: 44px; } }
` }));

  const PAGE = 20;
  const REREAD_MS = 20000;
  const TYPES = { all: 'All', page: 'Pages', image: 'Images', file: 'Files', url: 'Localhost' };
  const MAIN = 'main'; // the main chat in the agent filter

  function button(cls, text, testId, label, act) {
    const b = el('button', cls, text);
    b.type = 'button';
    b.dataset.testId = testId;
    set(b, { 'aria-label': label });
    b.onclick = act;
    return b;
  }
  async function copy(text, what, tell) {
    try {
      await navigator.clipboard.writeText(text);
      tell(`Copied ${what}.`);
    } catch { tell('Could not copy. The browser refused the clipboard.'); }
  }

  // "Created 25 Dec 18:02 · Updated 19:40", in the time of this device. The year only if it is not this one,
  // and the day of the update only if it is not the day of creation.
  function when(x) {
    const day = (d) => d.toLocaleDateString('en-GB', { day: 'numeric', month: 'short', ...(d.getFullYear() !== new Date().getFullYear() && { year: 'numeric' }) });
    const clock = (d) => d.toLocaleTimeString('en-GB', { hour: '2-digit', minute: '2-digit' });
    const [made, changed] = [x.created, x.updated].map((t) => t && new Date(t));
    const same = made && changed && made.toDateString() === changed.toDateString();
    return [made && `Created ${day(made)} ${clock(made)}`, changed && `Updated ${same ? '' : `${day(changed)} `}${clock(changed)}`].filter(Boolean).join(' · ');
  }

  /* ---------- One image, over the page and the side panel ---------- */
  const shot = el('dialog', 'shot'), shotName = el('h2', 'cut'), shotBody = el('div');
  let backTo = () => null; // finds the button that opened it, which a poll may have made again
  {
    const head = el('header'), close = button('btn icon', '', 'refs-image-close', 'Close', () => shot.close());
    close.title = 'Close (Esc)';
    close.append(icon('close'));
    shotName.id = 'refs-image-name';
    set(shot, { 'aria-labelledby': shotName.id, 'data-test-id': 'refs-image' });
    head.append(shotName, close);
    shot.append(head, shotBody);
    shot.onclick = (e) => { if (e.target === shot) shot.close(); };
    // Close is the only control, so the focus stays on it.
    shot.onkeydown = (e) => { if (e.key === 'Tab') e.preventDefault(); };
    shot.onclose = () => { shotBody.replaceChildren(); backTo()?.focus({ preventScroll: true }); };
    addEventListener('popstate', () => shot.close());
    document.body.append(shot);
  }
  function showImage(name, src, back) {
    const img = el('img');
    img.alt = name;
    img.onerror = () => shotBody.replaceChildren(Object.assign(el('p', '', 'Could not show this image. It may have been moved or deleted.'), { role: 'alert' }));
    // 300 or 150 is what the browser makes up when an SVG only has proportions.
    img.onload = () => { img.classList.toggle('free', /\.svg$/i.test(name) && (img.naturalWidth === 300 || img.naturalHeight === 150)); };
    img.src = src;
    backTo = back;
    put(shotName, name);
    shotName.title = name;
    shotBody.replaceChildren(img);
    shot.showModal();
  }

  // The tab and the side panel over it show the same session. The server looks an item up by its place in
  // the list that it sent last, so both use one answer. By session.
  const answers = new Map();
  function ask(id, stamp, again) {
    const known = answers.get(id);
    if (!again && known?.stamp === stamp) return known.body;
    const body = fetch(`/api/refs?session=${encodeURIComponent(id)}`).then((res) => {
      if (!res.ok) throw new Error(res.status);
      return res.json();
    });
    answers.set(id, { stamp, body });
    body.catch(() => { if (answers.get(id)?.body === body) answers.delete(id); });
    return body;
  }

  /* ---------- Tokens, also used by the step cards and the side panel ---------- */
  const FIELDS = [['input', 'Input'], ['output', 'Output'], ['cacheWrite', 'Cache write'], ['cacheRead', 'Cache read']];
  const all = (u) => FIELDS.reduce((n, [key]) => n + u[key], 0);
  const exact = (n) => n.toLocaleString('en-US');
  const short = (n) => (n < 1000 ? String(n) : n < 999950 ? `${(n / 1000).toFixed(1)}k` : `${(n / 1e6).toFixed(2)}M`);
  const isOpen = (a) => a.status === 'running' || a.status === 'waiting';
  // The sum for some agents. `missing` counts those with no token data, `open` says one still runs.
  function sumOf(agents) {
    let usage = null;
    for (const a of agents) if (a.usage) usage = Object.fromEntries(FIELDS.map(([key]) => [key, (usage?.[key] ?? 0) + a.usage[key]]));
    return { usage, missing: agents.filter((a) => !a.usage).length, open: agents.some(isOpen) };
  }
  const caveat = (sum) => [sum.missing && 'partial', sum.open && 'so far'].filter(Boolean).join(', ');
  const brief = (sum) => (sum.usage ? [`${short(all(sum.usage))} tokens incl. cache`, caveat(sum)].filter(Boolean).join(' · ') : '');
  const breakdown = (usage) => (usage ? [...FIELDS.map(([key, label]) => `${label} ${exact(usage[key])}`), `Total ${exact(all(usage))}`].join('\n') : '');
  // What the last request held, next to the most that the model takes. Not the total above, which adds up all requests.
  const size = (n) => (n < 1000 ? String(n) : n < 999500 ? `${Math.round(n / 1000)}k` : `${+(n / 1e6).toFixed(2)}M`);
  function context(c, number = size) {
    if (!c) return '';
    if (c.used === null) return 'compacted, new size known with the next answer';
    if (!c.max) return `${number(c.used)}, maximum unknown`;
    const part = (c.used / c.max) * 100;
    return `${number(c.used)} of ${number(c.max)} (${part < 1 ? 'under 1' : Math.round(part)}%)`;
  }
  const contextHint = (c) => (c ? [`Context of ${c.model || 'an unknown model'}: what the last request held, not the total of all requests.`, c.note].filter(Boolean).join('\n') : '');
  // Rows are { cells, cls }. The first cell of a row names it.
  function table(label, head, rows) {
    const node = el('table', 'usage num'), top = el('thead'), body = el('tbody');
    const row = (cells, heading, cls = '') => {
      const tr = el('tr', cls);
      cells.forEach((content, i) => {
        const cell = el(heading || !i ? 'th' : 'td');
        if (cell.tagName === 'TH') cell.scope = heading ? 'col' : 'row';
        cell.append(content);
        tr.append(cell);
      });
      return tr;
    };
    node.setAttribute('aria-label', label);
    top.append(row(head, true));
    body.append(...rows.map((r) => row(r.cells, false, r.cls)));
    node.append(top, body);
    return node;
  }

  // openAgent(id) shows a sub-agent in the side panel, steps(session) gives the steps as shown.
  // update(session) reads the list again when the session changed.
  // only: the id of a sub-agent, for the side panel. Then it is the plain list of what that one touched or named.
  function make(openAgent, steps, only = null) {
    const ids = only ? 'details-file' : 'refs'; // the start of the test ids
    const node = el('section', 'refs'), title = el('h3', '', 'References '), total = el('span', 'num'), bar = el('div', 'bar');
    const types = el('div', 'toggle'), search = el('input'), pick = el('select'), temp = el('label'), tick = el('input'), tempText = el('span');
    const list = el('ul', 'ref-list'), note = el('p', 'empty'), more = el('div', 'more');
    const state = { type: 'all', agent: only ?? '', text: '', temp: !!only, shown: PAGE };
    const previews = new Set(); // ids of the pages whose preview is open
    let session = null, items = null, stamp = '';
    let got = null, painted = ''; // the last answer of /api/refs, and what the two sections show
    const section = (title, testId, open) => {
      const box = el('details'), summary = el('summary', '', `${title} `), note = el('span', 'num'), body = el('div');
      box.open = open;
      summary.dataset.testId = testId;
      summary.append(note);
      box.append(summary, body);
      return { box, note, body };
    };
    const skills = section('Skills used', 'refs-skills', true), tokens = section('Tokens', 'refs-tokens', false);

    // Of the main chat. Closed, so that the references stay in view, and only read while it is open.
    const past = section('History of the main chat', 'refs-history', false), history = HistoryView.make(null, 'refs-history'), held = el('p', 'num held');
    past.body.append(history.node);
    const showHistory = () => { if (past.box.open && session) history.update(session, !!(session.mainWorking || session.waiting || session.status === 'active')); };
    past.box.ontoggle = showHistory;

    set(node, { 'aria-label': 'References' });
    title.append(total);
    set(types, { role: 'group', 'aria-label': 'Type' });
    for (const [type, label] of Object.entries(TYPES)) {
      const b = button('', `${label} `, `refs-type-${type}`, label, () => filter({ type }));
      b.removeAttribute('aria-label');
      b.dataset.type = type;
      b.append(el('small', 'num'));
      types.append(b);
    }
    set(search, { type: 'search', name: 'refs-search', 'aria-label': 'Search references', placeholder: 'Search name, path or report line…', autocomplete: 'off', spellcheck: 'false', 'data-test-id': 'refs-search' });
    search.oninput = () => filter({ text: search.value.trim().toLowerCase() });
    set(pick, { 'aria-label': 'Agent', 'data-test-id': 'refs-agent' });
    pick.onchange = () => filter({ agent: pick.value });
    set(tick, { type: 'checkbox', 'data-test-id': 'refs-temporary' });
    tick.onchange = () => filter({ temp: tick.checked });
    temp.append(tick, tempText);
    bar.append(types, search, pick, temp);
    note.setAttribute('role', 'status');
    const next = button('btn soft', '', `${ids}-show-more`, '', () => { state.shown += PAGE; draw(); });
    const rest = button('btn quiet', '', `${ids}-show-all`, '', () => { state.shown = Infinity; draw(); });
    for (const b of [next, rest]) b.removeAttribute('aria-label');
    more.append(next, rest);
    skills.box.hidden = tokens.box.hidden = true; // until the first answer
    // The page behind the side panel cannot speak, so there the message is repeated.
    const said = el('p', 'sr');
    said.setAttribute('role', 'status');
    const tell = (text) => { toast(text); put(said, text); };
    if (only) {
      node.classList.add('own');
      node.append(list, note, more, said);
    } else node.append(held, past.box, skills.box, tokens.box, title, bar, list, note, more);

    function filter(change) {
      Object.assign(state, change, { shown: PAGE });
      draw();
    }
    // An opencode session's sub-agents come with the answer, not with the session.
    const agentsNow = () => got?.agents ?? session.agents;
    const nameOf = (id) => (id === null ? 'Main session' : agentsNow().find((a) => a.id === id)?.description || 'Sub-agent with no description');
    // The agent's name, as a button if the side panel can show it.
    function who(id, testId) {
      const name = nameOf(id);
      return id !== null && session.agents.some((a) => a.id === id) ? button('by', name, testId, `Open ${name}`, () => openAgent(id)) : el('span', 'by', name);
    }

    function drawSkills(groups) {
      const byName = new Map(); // skill -> who used it and how
      for (const use of [...got.skills].sort((a, b) => (a.at < b.at ? -1 : a.at > b.at ? 1 : 0))) {
        const users = byName.get(use.skill) ?? byName.set(use.skill, new Map()).get(use.skill);
        const key = `${use.agent} ${use.via}`;
        users.set(key, { agent: use.agent, via: use.via, times: (users.get(key)?.times ?? 0) + 1 });
      }
      const rows = el('ul', 'skills');
      [...byName].forEach(([skill, users], i) => {
        const li = el('li'), inside = el('ul'), box = el('div', 'who');
        const times = [...users.values()].reduce((n, u) => n + u.times, 0);
        li.append(el('b', '', skill), el('span', 'did num', ` · ${count(times, 'use')}`));
        for (const u of users.values()) {
          const item = el('li'), step = groups.find((g) => g.agents.some((a) => a.id === u.agent))?.title;
          const facts = [step, u.times > 1 && `${u.times} times`, u.via === 'command' && 'slash command'].filter(Boolean).join(' · ');
          item.append(who(u.agent, `refs-skill-agent-${i + 1}-${u.agent}`), el('span', 'did num', facts && ` · ${facts}`));
          inside.append(item);
        }
        box.append(inside);
        li.append(box);
        rows.append(li);
      });
      put(skills.note, byName.size);
      skills.body.replaceChildren(byName.size ? rows : el('p', 'empty', 'No skills used in this session.'));
    }

    function drawTokens(groups) {
      const agents = agentsNow();
      const main = { usage: got.mainUsage ?? session.mainUsage, status: session.mainWorking || session.waiting || (got.agents && session.status === 'active') ? 'running' : 'done' };
      const whole = sumOf([main, ...agents]);
      const numbers = (usage) => (usage ? [...FIELDS.map(([key]) => exact(usage[key])), exact(all(usage))] : ['', '', '', '', 'no data']);
      const named = (content, note) => {
        const box = el('span');
        box.append(content, note ? ` (${note})` : '');
        return box;
      };
      const rows = [
        { cls: 'sum', cells: [named('Whole session', caveat(whole)), ...numbers(whole.usage)] },
        { cls: '', cells: [named('Main session', main.usage && caveat(sumOf([main]))), ...numbers(main.usage)] },
      ];
      for (const g of groups) {
        const sum = sumOf(g.agents);
        rows.push({ cls: 'sum', cells: [named(g.title, sum.usage && caveat(sum)), ...numbers(sum.usage)] });
        for (const a of g.agents) rows.push({ cls: 'sub', cells: [named(who(a.id, `refs-tokens-agent-${a.id}`), a.usage && caveat(sumOf([a]))), ...numbers(a.usage)] });
      }
      put(tokens.note, whole.usage ? [`${exact(all(whole.usage))} incl. cache`, caveat(whole)].filter(Boolean).join(' · ') : 'no data');
      const box = el('div', 'usage-box');
      set(box, { tabindex: 0, role: 'region', 'aria-label': 'Token usage by step', 'data-test-id': 'refs-tokens-table' });
      box.append(table('Token usage by step and sub-agent', ['Who', ...FIELDS.map(([, label]) => label), 'Total'], rows));
      tokens.body.replaceChildren(whole.usage ? box : el('p', 'empty', 'The logs of this session hold no token data.'));
    }

    function drawUsed() {
      if (only || !got.skills) return; // a Node server that has not been restarted serves this file with the old answer
      skills.box.hidden = tokens.box.hidden = false;
      // Made again only on a change, so focus and the table's scroll position stay.
      const seen = JSON.stringify([got.skills, got.mainUsage ?? session.mainUsage, agentsNow().map((a) => [a.id, a.description, a.status, a.usage]), session.mainWorking, session.waiting, session.status]);
      if (seen === painted) return;
      painted = seen;
      const focus = [skills.body, tokens.body].some((b) => b.contains(document.activeElement)) && document.activeElement.dataset.testId;
      const left = $('.usage-box', tokens.body)?.scrollLeft;
      const groups = steps({ agents: agentsNow() }, Date.now());
      drawSkills(groups);
      drawTokens(groups);
      if (left) $('.usage-box', tokens.body).scrollLeft = left;
      if (focus) node.querySelector(`[data-test-id="${CSS.escape(focus)}"]`)?.focus({ preventScroll: true });
    }
    // The time is only for the browser, which would show the picture of an address it has seen again.
    const address = (x) => `/api/file?session=${encodeURIComponent(session.id)}&ref=${x.at}&id=${x.id}&time=${encodeURIComponent(x.updated)}`;
    const shortOf = (x) => (x.type === 'url' ? x.path.replace(/^https?:\/\//, '') : x.name);
    function folderOf(x) {
      if (x.type === 'url') return 'Address on this computer';
      const dir = x.path.slice(0, Math.max(0, x.path.length - x.name.length - 1)), cwd = session.cwd || '', same = (a, b) => a.toLowerCase() === b.toLowerCase();
      if (x.temporary) return `Temporary · ${dir.split(/[\\/]/).pop()}`;
      if (cwd && same(dir, cwd)) return 'Project root';
      return cwd && same(dir.slice(0, cwd.length), cwd) && /[\\/]/.test(dir[cwd.length]) ? dir.slice(cwd.length + 1) : dir;
    }

    async function openOutside(b, url, x) {
      b.disabled = true;
      put(said, '');
      try {
        const res = await fetch(url, {
          method: 'POST',
          headers: { 'content-type': 'application/json', 'x-open-token': $('meta[name="open-token"]').content },
          body: JSON.stringify({ session: session.id, ref: x.at, id: x.id }),
        });
        const { message } = await res.json();
        tell(res.ok ? `Opened ${message}` : `Not opened. ${message}`);
        if (!res.ok) read(true); // the list may have changed
      } catch (e) { tell(`Not opened. ${e.message}`); }
      b.disabled = false;
    }

    function touched(by) {
      const own = only && by.agent === only, li = el('li'), name = own ? 'This sub-agent' : nameOf(by.agent), open = by.agent !== null && session.agents.find((a) => a.id === by.agent);
      const who = open && !own ? button('by', name, `${ids}-agent-${by.agent}`, `Open ${name}`, () => openAgent(by.agent)) : el('span', 'by', name);
      li.append(who, el('span', 'did num', ` · ${by.verbs.join(' and ') || 'mentioned'}${by.times > 1 ? ` · ${by.times} times` : ''}`));
      if (by.line) li.append(Object.assign(el('q', '', by.line), { title: by.line }));
      else li.append(el('p', 'did', by.agent === null ? 'The main chat does not mention it.' : ['running', 'waiting'].includes(open?.status) ? 'No report yet.' : 'Its report does not mention it.'));
      return li;
    }

    function preview(x) {
      const box = el('div', 'preview'), frame = el('iframe');
      // An empty sandbox: no scripts, no forms, no access to this page. Set before the address.
      frame.setAttribute('sandbox', '');
      frame.title = `Preview of ${x.name}`;
      frame.src = address(x);
      box.append(frame);
      return box;
    }

    function fill(li) {
      const x = li.item, n = li.place, short = shortOf(x), missing = x.state === 'missing', isFile = x.type !== 'url';
      const row = el('div', `ref${missing ? ' missing' : ''}`), thumb = el('div', 'thumb'), name = el('p', 'name'), who = el('div', 'who'), acts = el('div', 'acts');
      const plain = missing ? 'gone' : isFile ? /\.([^.]+)$/.exec(x.name)?.[1].slice(0, 7) ?? 'file' : 'local';
      thumb.setAttribute('aria-hidden', 'true');
      if (x.preview === 'image') {
        const img = el('img');
        set(img, { alt: '', loading: 'lazy', width: 72, height: 52 });
        img.onerror = () => { thumb.textContent = plain; };
        img.src = address(x);
        thumb.append(img);
      } else thumb.textContent = plain;

      name.append(el('b', '', short), Object.assign(el('span', '', folderOf(x)), { title: x.path }));
      if (x.created || x.updated) name.append(el('span', 'when num', when(x)));
      if (missing) name.append(el('span', 'gone', 'Not found on this computer. Moved or deleted.'));
      if (x.state === 'unchecked') name.append(el('span', 'note', 'Not a full path on this computer. Not checked.'));
      if (x.state === 'file' && !x.written && !x.preview && ['page', 'image'].includes(x.type)) name.append(el('span', 'note', `No preview: only files in the project or temporary folder${x.type === 'image' ? ', or in a folder or git repository this session wrote in,' : ''} are shown.`));

      const [first, ...others] = only ? [...x.by].sort((a, b) => (b.agent === only) - (a.agent === only)) : x.by, top = el('ul');
      top.append(touched(first));
      who.append(top);
      if (others.length) {
        const details = el('details'), all = el('ul'), summary = el('summary', '', count(others.length, 'more agent'));
        summary.dataset.testId = `${ids}-more-agents-${n}`;
        all.append(...others.map(touched));
        details.append(summary, all);
        who.append(details);
      }

      if (isFile) {
        if (x.preview === 'image') {
          const look = button('btn soft', 'Preview', `${ids}-preview-${n}`, `Preview of ${short}`, () => showImage(x.name, address(li.item), () => $(`[data-key="${x.id}"] .acts button`, list)));
          set(look, { 'aria-haspopup': 'dialog' });
          acts.append(look);
        } else if (x.preview) {
          const label = (on) => ({ 'aria-expanded': on, 'aria-label': `${on ? 'Hide preview' : 'Preview'} of ${short}` });
          const look = button('btn soft', previews.has(x.id) ? 'Hide preview' : 'Preview', `${ids}-preview-${n}`, '', () => {
            const on = !previews.has(x.id);
            if (on) { previews.add(x.id); row.append(preview(li.item)); if (only) row.lastChild.scrollIntoView({ block: 'nearest' }); } else { previews.delete(x.id); row.querySelector('.preview')?.remove(); }
            put(look, on ? 'Hide preview' : 'Preview');
            set(look, label(on));
          });
          set(look, label(previews.has(x.id)));
          acts.append(look);
        }
        if (x.preview === 'html') {
          const browser = button('btn quiet', 'Open in browser', `${ids}-open-in-browser-${n}`, `Open ${short} in browser`, () => openOutside(browser, '/api/open-file', li.item));
          browser.title = 'Opens the real file. Its scripts will run.';
          acts.append(browser);
        }
        if (x.folder) {
          const folder = button('btn quiet', 'Open folder', `${ids}-open-folder-${n}`, `Open folder of ${short}`, () => openOutside(folder, '/api/open-folder', li.item));
          acts.append(folder);
        }
        acts.append(button('btn quiet', 'Copy path', `${ids}-copy-path-${n}`, `Copy path of ${short}`, () => copy(x.path, 'path', tell)));
      } else {
        const link = el('a', 'btn soft', 'Open');
        set(link, { href: x.path, target: '_blank', rel: 'noopener noreferrer', title: `${x.path} (new tab)`, 'aria-label': `Open ${x.path} in a new tab`, 'data-test-id': `${ids}-open-local-${n}` });
        acts.append(link, button('btn quiet', 'Copy address', `${ids}-copy-address-${n}`, `Copy ${x.path}`, () => copy(x.path, 'address', tell)));
      }
      row.append(thumb, name, acts, who);

      // The row is made again only when its item changed. What the user opened in it stays open.
      const old = li.firstChild, focus = old?.contains(document.activeElement) && document.activeElement.dataset.testId;
      // A file that changed is shown as it is now.
      const kept = li.updated === x.updated && old?.querySelector('.preview');
      li.updated = x.updated;
      const opened = x.preview && previews.has(x.id) && (kept || preview(x));
      if (opened) row.append(opened);
      if (old?.querySelector('details')?.open && others.length) $('details', who).open = true;
      li.replaceChildren(row);
      if (focus) row.querySelector(`[data-test-id="${CSS.escape(focus)}"]`)?.focus({ preventScroll: true });
    }

    function draw() {
      const all = items || [], isTemp = (x) => !!x.temporary;
      const agents = [null, ...session.agents.map((a) => a.id)].filter((id) => all.some((x) => x.by.some((b) => b.agent === id)));
      sync(pick, ['', ...agents.map((id) => id ?? MAIN)], (v) => v, (v) => new Option('', v), (o, v) => put(o, v === '' ? 'Every agent' : nameOf(v === MAIN ? null : v)));
      if (!only && ![...pick.options].some((o) => o.value === state.agent)) state.agent = '';
      if (pick.value !== state.agent) pick.value = state.agent;
      put(tempText, `Temporary files (${all.filter(isTemp).length})`);
      const base = all.filter((x) => (state.temp || !isTemp(x))
        && (!state.agent || x.by.some((b) => (b.agent ?? MAIN) === state.agent))
        && (!state.text || `${x.path}\n${x.by.map((b) => b.line).join('\n')}`.toLowerCase().includes(state.text)));
      const found = base.filter((x) => state.type === 'all' || x.type === state.type);
      for (const b of types.children) {
        put(b.lastChild, base.filter((x) => b.dataset.type === 'all' || x.type === b.dataset.type).length);
        set(b, { 'aria-pressed': b.dataset.type === state.type });
      }
      put(total, items ? found.length : '');
      bar.hidden = !all.length;
      sync(list, found.slice(0, state.shown), (x) => x.id, () => el('li'), (li, x, i) => {
        const seen = JSON.stringify([{ ...x, at: 0 }, x.by.map((b) => session.agents.find((a) => a.id === b.agent)?.status), i]);
        li.item = x;
        li.place = i + 1;
        if (li.seen === seen) {
          // Only its place may be new. A picture that still has to load must ask for the new one.
          const img = $('.thumb img', li);
          if (img && !img.complete && img.getAttribute('src') !== address(x)) img.src = address(x);
          return;
        }
        li.seen = seen;
        fill(li);
      });
      if (items) put(note, only ? (found.length ? '' : 'No files, screenshots or local addresses from this sub-agent.') : !all.length ? 'No files, screenshots or local addresses in this session.' : found.length ? '' : `Nothing matches.${!state.temp && all.some(isTemp) ? ' Clear the search and filters, or tick Temporary files.' : ' Clear the search and filters.'}`);
      const left = Math.max(0, found.length - state.shown);
      more.hidden = !left;
      put(next, `Show ${Math.min(PAGE, left)} more`);
      put(rest, `Show all ${found.length}`);
    }

    async function read(again) {
      const mine = stamp;
      try {
        const answer = await ask(session.id, mine, again);
        if (mine !== stamp) return;
        got = answer;
        items = got.items.map((x, at) => ({ ...x, at }));
        draw();
        drawUsed();
      } catch (e) {
        if (mine !== stamp) return;
        stamp = ''; // the next poll tries again
        put(note, `Could not read the references (${e.message}). Retrying.`);
      }
    }

    function update(s) {
      session = s;
      held.hidden = !s.mainContext;
      put(held, `Context of the main chat: ${context(s.mainContext)}`);
      held.title = contextHint(s.mainContext);
      if (!only) showHistory();
      // Also now and then without news in the session: a file can change on the disk alone.
      const now = `${s.lastActivity} ${s.status} ${Math.floor(Date.now() / REREAD_MS)}`;
      if (now === stamp) return;
      if (!items) {
        bar.hidden = more.hidden = true;
        put(note, 'Loading…');
      }
      stamp = now;
      read();
    }
    return { node, update };
  }

  return { make, FIELDS, all, exact, sumOf, brief, breakdown, table, context, contextHint };
})();
