// The inside of an open session (steps, timeline, canvas, references) and its sub-agent side panel, used by the Sessions page.
const RunsDraw = (() => {
  const { el, put, set, count, icon, mark, sync, md, toast, makePanel, makeCanvas } = Dash;
  document.head.append(Object.assign(document.createElement('style'), { textContent: `
  .inside { padding: 0.35rem 1.25rem 1.25rem 2.95rem; container-type: inline-size; }
  .waiting > .inside { padding-top: 0; }
  .tools { display: flex; align-items: center; justify-content: space-between; gap: 1rem; margin: 1.1rem 0 1rem -0.15rem; }
  .tool-acts { display: flex; flex-wrap: wrap; gap: 0.4rem; margin-left: auto; }
  .result { max-height: 16rem; }
  .local { display: flex; flex-wrap: wrap; gap: 0.4rem; margin-top: 0.6rem; }
  .local .btn { max-width: 100%; }
  .inside details { margin-top: 1.1rem; }
  summary { width: max-content; color: var(--muted); cursor: pointer; }
  details p { margin-top: 0.4rem; max-width: 74ch; max-height: 20rem; white-space: pre-wrap; overflow-wrap: anywhere; }
  .sid { width: 5.2rem; height: 1.4rem; flex: none; border-radius: 4px; background: var(--tint); color: var(--muted); font: 0.86rem/1.4rem var(--mono); text-align: center; }
  .link { color: var(--accent); text-decoration: underline; text-underline-offset: 3px; }

  .question { margin: 0 -1.25rem 0 -2.95rem; padding: 1.1rem 1.25rem 1.15rem 2.95rem; background: var(--wait-tint); border-bottom: 1px solid var(--line); }
  .question h3 { font-size: 1.22rem; line-height: 1.4; font-weight: 600; white-space: pre-wrap; overflow-wrap: anywhere; }
  .question ol { margin: 0.6rem 0 0; }
  .question ol:empty { display: none; }
  .question li { display: grid; grid-template-columns: 1.4rem 13rem minmax(0, 1fr); gap: 0 0.5rem; padding: 0.25rem 0; overflow-wrap: anywhere; }
  .question li b { font-weight: 600; }
  .question > p { margin-top: 0.5rem; }

  /* Steps: left to right, then the next row. One column is one step; cards stacked in it ran in parallel. */
  .steps { display: grid; grid-template-columns: repeat(auto-fit, minmax(11.5rem, 1fr)); gap: 1.25rem 0.75rem; margin: -4px; padding: 4px; }
  .steps > li { display: flex; flex-direction: column; min-width: 0; }
  .col-head { min-height: 4.4rem; margin-bottom: 0.6rem; padding: 0 0.1rem 0.4rem; border-bottom: 2px solid var(--text); }
  .steps h4 { font-size: 1rem; line-height: 1.35; font-weight: 600; }
  .col-head p { color: var(--muted); font-size: 0.89rem; line-height: 1.4; }
  .steps ul { display: grid; gap: 0.5rem; }
  .cell { display: flex; flex-direction: column; gap: 0.2rem; width: 100%; min-height: 3.6rem; padding: 0.55rem 0.7rem; border: 1px solid var(--line); border-radius: 8px; background: var(--surface); line-height: 1.35; transition: transform 140ms var(--ease-out), background-color 120ms ease; }
  button.cell:active { transform: scale(0.98); }
  .cell .name { font-weight: 600; overflow-wrap: anywhere; }
  .cell .meta { display: flex; flex-wrap: wrap; align-items: center; gap: 0.1rem 0.35rem; color: var(--muted); font-size: 0.89rem; }
  .cell .meta .mark { width: 0.95rem; height: 0.95rem; }
  .cell .meta .files { margin-left: auto; }
  .cell.running { border-color: var(--accent); background: var(--tint); }
  .cell.running .state { color: var(--accent); }
  .cell.unknown { border-style: dashed; border-color: var(--warn); }
  .cell.unknown .state, .cell.unknown .slot { color: var(--warn); }
  .cell.waiting { border: 2px solid var(--wait-edge); background: var(--wait-tint); }
  .cell.waiting .meta { color: var(--text); }
  .cell.root { background: var(--bg); }
  .cell.root .state { flex: 1; }
  .cell.root.running { background: var(--tint); }
  .cell.root.waiting { background: var(--wait-tint); }
  .why { font-size: 0.89rem; font-weight: 600; white-space: pre-wrap; overflow-wrap: anywhere; }
  .halt { display: flex; flex-wrap: wrap; gap: 0.35rem; }
  .halt p { flex: 1 1 100%; }
  .halt p:empty { display: none; }
  .tool-acts .shut.asks { order: 1; flex: 1 1 100%; justify-content: flex-end; }
  .tool-acts .shut p { text-align: right; }
  .halt .risk { color: var(--danger); box-shadow: inset 0 0 0 1px var(--danger); }
  /* On a step card it is the lower end of the card. */
  .cell:has(+ .halt:not([hidden])) { padding-bottom: 0.3rem; border-bottom: 0; border-radius: 8px 8px 0 0; }
  .cell + .halt { padding: 0.15rem 0.7rem 0.6rem; border: 1px solid var(--line); border-top: 0; border-radius: 0 0 8px 8px; }
  .running + .halt { border-color: var(--accent); background: var(--tint); }
  .unknown + .halt { border-style: dashed; border-color: var(--warn); }
  .waiting + .halt { border: 2px solid var(--wait-edge); border-top: 0; background: var(--wait-tint); }
  .files { display: inline-flex; flex: none; align-items: center; gap: 0.2rem; color: var(--muted); font-size: 0.89rem; font-weight: 400; }
  .files svg { width: 0.95rem; height: 0.95rem; }
  .cell[aria-expanded="true"] { border-color: var(--accent); box-shadow: 0 0 0 2px var(--accent); }

  /* Timeline: steps down the page, time across it. Bars that overlap ran together. */
  .flow { --g: 10.6rem; --n: 19.5rem; --d: 5.5rem; position: relative; padding-top: 2rem; }
  .ticks { position: absolute; inset: 0 var(--d) 0 calc(var(--g) + var(--n)); color: var(--muted); font-size: 0.86rem; }
  .ticks span { position: absolute; top: 0; bottom: 0; padding-left: 0.4rem; border-left: 1px solid var(--line); white-space: nowrap; }
  .phase { position: relative; display: grid; grid-template-columns: var(--g) minmax(0, 1fr); }
  .phase + .phase { margin-top: 0.6rem; }
  .phase h4 { padding: 0.28rem 1rem 0 0; font-size: 1rem; font-weight: 600; }
  .ag { display: grid; grid-template-columns: var(--n) minmax(0, 1fr) var(--d); align-items: center; width: 100%; height: 2.05rem; border-radius: 6px; }
  .ag .n { display: flex; align-items: center; gap: 0.5rem; min-width: 0; padding: 0 1rem 0 0.6rem; }
  .lane { position: relative; height: 0.6rem; }
  .lane i { position: absolute; inset: 0 auto; min-width: 5px; border-radius: 3px; background: var(--done); }
  .ag .d { padding-right: 0.6rem; text-align: right; font-size: 0.89rem; color: var(--muted); opacity: 0; white-space: nowrap; }
  .ag:focus-visible .d, .ag.running .d, .ag[aria-expanded="true"] .d { opacity: 1; }
  .ag.running .lane i { background: var(--accent); }
  .ag.running .n, .ag.running .d { color: var(--accent); }
  .ag.unknown .lane i { background: repeating-linear-gradient(135deg, var(--warn) 0 3px, transparent 3px 6px); box-shadow: inset 0 0 0 1px var(--warn); }
  .ag.unknown .slot { color: var(--warn); }
  .ag.waiting { background: var(--wait-tint); }
  .ag.waiting .lane i { background: var(--wait); box-shadow: inset 0 0 0 1px var(--wait-edge); }
  .ag[aria-expanded="true"] { box-shadow: inset 0 0 0 1.5px var(--accent); background: var(--tint); }
  @container (max-width: 820px) {
    .flow { --g: 0rem; --n: 14rem; } .phase { display: block; } .phase h4 { padding: 0.4rem 0.6rem 0.1rem; }
    .question li { grid-template-columns: 1.4rem minmax(0, 1fr); } .question li span:last-child { grid-column: 2; }
  }
  @container (max-width: 480px) { .flow { --n: 9rem; --d: 0rem; } .ag .d { display: none; } }

  .inside .stage { border: 1px solid var(--line); border-radius: 8px; }

  #view header .why { margin-top: 0.5rem; padding: 0.5rem 0.7rem; max-height: 30dvh; overflow: auto; border-radius: 6px; background: var(--wait); color: var(--on-wait); }
  .preview { margin: 0.1rem 0 0.7rem; border: 1px solid var(--line); border-radius: 8px; overflow: hidden; background: #fff; color: #15181b; }
  .preview iframe { display: block; width: 100%; height: 20.5rem; border: 0; }

  @media (hover: hover) and (pointer: fine) {
    button.cell:not(.running, .waiting):hover, .ag:not(.waiting):hover { background: var(--tint); }
    .ag:hover .d { opacity: 1; }
    summary:hover, .sid:hover { color: var(--text); }
  }
  @media (pointer: coarse) { .ag, .cell { min-height: 44px; } .ag .d { opacity: 1; } }
  @media (max-width: 760px) {
    .inside { padding-left: 1rem; padding-right: 1rem; } .question { margin: 0 -1rem; padding-left: 1rem; } .tools { flex-wrap: wrap; }
  }
  @media (prefers-reduced-motion: reduce) { button.cell:active { transform: none; } }
` }));

  const LABELS = { waiting: 'Waiting for you', running: 'Running', done: 'Finished', stopped: 'Stopped', unknown: 'Unknown' };
  const MODES = ['steps', 'timeline', 'canvas', 'references'];
  const mainState = (s) => (s.waiting ? 'waiting' : s.mainWorking ? 'running' : '');
  const mainLabel = (s) => (s.waiting ? LABELS.waiting : s.readingReport ? 'Working: reading sub-agent report' : 'Working');
  const statusOf = (a) => (Object.hasOwn(LABELS, a.status) ? a.status : 'unknown');
  const nameOf = (a) => a.description || 'Sub-agent with no description';
  const time = (t) => { const ms = new Date(t || NaN).getTime(); return isNaN(ms) ? null : ms; };
  const span = (ms) => {
    const s = Math.round(ms / 1000);
    return s < 60 ? `${s}s` : s < 3600 ? `${Math.floor(s / 60)}m ${s % 60}s` : s < 86400 ? `${Math.floor(s / 3600)}h ${Math.floor(s / 60) % 60}m` : `${Math.floor(s / 86400)}d ${Math.floor(s / 3600) % 24}h`;
  };
  // claude-opus-5-6 -> Opus 5.6, claude-3-5-sonnet-20241022 -> Sonnet 3.5. Anything else is shown as logged.
  function modelOf(a) {
    const id = a.model || '';
    const now = id.match(/claude-([a-z]+)-(\d{1,2})(?:-(\d{1,2}))?(?!\d)/), old = id.match(/claude-(\d)(?:-(\d))?-([a-z]+)/);
    const [family, major, minor] = now ? now.slice(1) : old ? [old[3], old[1], old[2]] : [];
    return family ? `${family[0].toUpperCase()}${family.slice(1)} ${major}${minor ? `.${minor}` : ''}` : id;
  }
  // Start and end in ms. A running agent ends at "now"; missing times give null.
  const isOpen = (a) => a.status === 'running' || a.status === 'waiting';
  function range(a, now) {
    const from = time(a.started);
    if (from === null) return null;
    return [from, Math.max(from, (isOpen(a) ? now : time(a.ended)) ?? from)];
  }
  function took(a, now) {
    const r = range(a, now);
    if (!r || (!isOpen(a) && time(a.ended) === null)) return 'time unknown';
    const length = span(r[1] - r[0]);
    return isOpen(a) ? `${length} so far` : a.status === 'done' || a.status === 'stopped' ? length : `last seen after ${length}`;
  }
  const facts = (...parts) => parts.filter(Boolean).join(' · ');

  // A step is a batch that was all running at the same moment: in start order, a sub-agent joins the
  // current step only if it started before the first one in that step to finish had finished.
  // So one long sub-agent cannot chain the ones that ran one after another into a single step.
  function batches(agents, now) {
    const timed = agents.map((a) => [a, range(a, now)]).filter((x) => x[1]).sort((x, y) => x[1][0] - y[1][0]);
    const steps = [];
    let firstEnd = -Infinity;
    for (const [a, [from, to]] of timed) {
      if (from < firstEnd) {
        steps.at(-1).push(a);
        firstEnd = Math.min(firstEnd, to);
      } else {
        steps.push([a]);
        firstEnd = to;
      }
    }
    return steps;
  }
  // The steps as shown, with the agents that have no start time last.
  function groups(s, now) {
    const list = batches(s.agents, now).map((agents, i) => ({ key: `step-${i}`, title: `Step ${i + 1}`, note: agents.length > 1 ? `${agents.length} in parallel` : '1 on its own', agents }));
    const untimed = s.agents.filter((a) => !range(a, now));
    if (untimed.length) list.push({ key: 'untimed', title: 'Start time unknown', note: count(untimed.length, 'sub-agent'), agents: untimed });
    return list;
  }

  // Set by the page: agent(id), mode(name), again(session id), here(session), session(id), stop(session id, agent id or null), close(session).
  let go = {};

  const setPicked = (node, on) => { set(node, { 'aria-expanded': on }); };
  function filesMark() {
    const node = el('span', 'files num');
    node.append(icon('file'), el('span'), el('span', 'sr'));
    return node;
  }
  function putFiles(node, a) {
    const n = a.files || 0;
    node.hidden = !n;
    node.title = count(n, 'file');
    put(node.children[1], n || '');
    put(node.children[2], n === 1 ? ' file' : ' files');
  }

  /* ---------- Which session it is ---------- */
  const TOOLS = { claude: 'Claude', codex: 'Codex', opencode: 'opencode', shell: 'Shell' };
  const toolName = (s) => { const tool = s.terminal?.tool ?? s.source ?? 'claude'; return TOOLS[tool] ?? tool; };
  // Where it was opened.
  const OPENED = { app: 'in this app', dash: 'in your terminal', outside: 'outside the dashboard' };
  // The server is only sure of what it runs itself, and of a Claude session that runs now.
  const openedOf = (s) => OPENED[s.opened] ?? 'origin unknown';
  // The start of the id, which copies all of it. A shell has none, and opencode only after the first prompt.
  function makeId(testId) {
    const b = el('button', 'sid');
    b.type = 'button';
    b.translate = false;
    b.dataset.testId = testId;
    b.update = ({ id }) => {
      b.hidden = id.startsWith('terminal-');
      put(b, id.replace(/^ses_/, '').slice(0, 8));
      b.title = `${id}\nClick to copy`;
      set(b, { 'aria-label': `Copy session ID ${id}` });
      b.onclick = () => copyText(id, 'session ID');
    };
    return b;
  }

  /* ---------- Stop and close ---------- */
  // Only the server's own terminals can be stopped from here. "unknown" is quiet, as during a long command.
  const runsHere = (s) => !!s.terminal && s.terminal.exited === null;
  const canStop = (s, a) => s.source !== 'codex' && runsHere(s) && (isOpen(a) || (a.status === 'unknown' && s.status === 'active'));
  // The first click asks, the second acts. Cancel comes first, so that a double click does nothing.
  // words: the button, the button that confirms, and what shows meanwhile.
  function makeConfirm([text, confirm, busy], testId, act) {
    const box = el('div', 'halt'), add = (className, text, id, act) => {
      const b = el('button', `btn ${className}`, text);
      b.type = 'button';
      b.dataset.testId = id;
      b.onclick = act;
      box.append(b);
      return b;
    };
    const show = (asks) => { first.hidden = asks; cancel.hidden = sure.hidden = note.hidden = !asks; box.classList.toggle('asks', asks); };
    const first = add('risk', text, testId, () => { show(true); cancel.focus(); });
    const cancel = add('quiet', 'Cancel', `${testId}-cancel`, () => { show(false); first.focus(); });
    const sure = add('risk', confirm, `${testId}-confirm`, async () => {
      show(false);
      first.disabled = true;
      put(first, busy);
      await act();
      first.disabled = false;
      put(first, text);
    });
    const note = el('p');
    note.id = `${testId}-note`;
    first.after(note);
    box.onkeydown = (e) => { if (e.key === 'Escape' && first.hidden) { e.stopPropagation(); cancel.click(); } };
    set(box, { role: 'group' });
    show(false);
    // label: what it does, in full. about: what the user has to know before confirming.
    box.update = (on, label, about = '') => {
      if (!on) show(false);
      box.hidden = !on;
      put(note, about);
      if (about) set(sure, { 'aria-describedby': note.id });
      set(box, { 'aria-label': label });
      set(first, { 'aria-label': label });
      set(sure, { 'aria-label': `Confirm: ${label[0].toLowerCase()}${label.slice(1)}` });
    };
    return box;
  }
  const makeStop = (session, agent, testId) => makeConfirm(['Stop', 'Confirm stop', 'Stopping…'], testId, () => go.stop(session, agent));

  // A shell in the folder of the session.
  function makeHere(testId) {
    const b = el('button', 'btn quiet', 'Terminal here');
    b.type = 'button';
    b.title = 'Open a shell in this folder (T)';
    b.dataset.testId = testId;
    b.update = (s) => { b.hidden = !s.cwd; b.onclick = () => go.here(s); };
    return b;
  }

  // For a program running in a terminal of the server.
  function makeClose(testId, shell = false) {
    let now = null;
    const text = shell ? 'Close shell' : 'Close session';
    const box = makeConfirm([text, 'Confirm close', 'Closing…'], testId, () => go.close(now)), update = box.update;
    box.classList.add('shut');
    box.firstChild.className = 'btn quiet';
    box.update = (s) => {
      now = s;
      const t = s.terminal, name = toolName(s);
      update(runsHere(s), text, t && [
        `Ends ${shell ? 'the shell' : name} and what it started.`,
        shell ? 'Its output is gone after 10 minutes.' : t.only ? 'Nothing is recorded yet, so it cannot be resumed.' : 'The history stays, so you can resume it.',
        t.dash && document.documentElement.dataset.os === 'windows' && 'Its terminal tab closes too, with everything that runs in that tab.',
      ].filter(Boolean).join(' '));
    };
    return box;
  }

  /* ---------- Steps ---------- */
  // A short total, with the exact numbers on hover. Nothing when the log holds none.
  function putTokens(node, usage, text) {
    node.hidden = !usage;
    node.title = RefsView.breakdown(usage);
    put(node, text);
  }
  function putContext(node, c) {
    node.hidden = !c;
    node.title = RefsView.contextHint(c);
    put(node, `Context ${RefsView.context(c)}`);
  }
  function drawSteps(list, s, picked, now) {
    sync(list, [{ key: 'main' }, ...groups(s, now)], (c) => c.key, (c) => {
      const li = el('li'), head = el('div', 'col-head');
      head.append(el('h4', '', c.agents ? '' : 'Orchestrator'), el('p', 'num', c.agents ? '' : 'Main chat, hands out the jobs'));
      if (c.agents) li.append(head, el('ul'));
      else {
        const cell = el('div', 'cell root'), state = el('span', 'meta');
        state.append(el('span', 'slot'), el('span', 'state'));
        cell.append(el('span', 'name', 'Main session'), state, el('span', 'meta num'), el('span', 'meta num'));
        li.append(head, cell);
      }
      if (c.agents) head.append(el('p', 'num'));
      return li;
    }, (li, c) => {
      const [head, content] = li.children;
      if (!c.agents) {
        const state = mainState(s), line = content.children[1];
        putTokens(content.children[2], s.mainUsage, RefsView.brief({ usage: s.mainUsage, open: !!state }));
        putContext(content.children[3], s.mainContext);
        content.className = `cell root ${state}`;
        line.hidden = !state;
        mark(line.children[0], state);
        put(line.children[1], state && mainLabel(s));
        return;
      }
      put(head.children[0], c.title);
      put(head.children[1], c.note);
      const sum = RefsView.sumOf(c.agents);
      putTokens(head.children[2], sum.usage, RefsView.brief(sum));
      sync(content, c.agents, (a) => a.id, (a) => {
        const item = el('li'), card = el('button', 'cell'), state = el('span', 'meta'), more = el('span', 'meta num');
        card.type = 'button';
        card.onclick = () => go.agent(a.id);
        card.dataset.agent = a.id;
        card.dataset.testId = `runs-step-agent-overview-${s.id}-${a.id}`;
        state.append(el('span', 'slot'), el('span', 'state'));
        more.append(el('span'), filesMark());
        card.append(el('span', 'name'), state, more, el('span', 'meta num'), el('span', 'meta num'), el('span', 'why'));
        item.append(card, makeStop(s.id, a.id, `runs-stop-agent-${s.id}-${a.id}`));
        return item;
      }, (item, a) => {
        item.lastChild.update(canStop(s, a), `Stop ${nameOf(a)}`);
        const card = item.firstChild, [title, state, more, used, held, why] = card.children, status = statusOf(a);
        putTokens(used, a.usage, RefsView.brief(RefsView.sumOf([a])));
        putContext(held, a.context);
        card.className = `cell ${status}`;
        setPicked(card, picked === a.id);
        put(title, nameOf(a));
        mark(state.children[0], status);
        put(state.children[1], LABELS[status]);
        put(more.children[0], facts(took(a, now), modelOf(a)));
        putFiles(more.children[1], a);
        why.hidden = status !== 'waiting' || !a.waitingFor;
        put(why, a.waitingFor || '');
      });
    });
  }

  /* ---------- Timeline ---------- */
  const MIN = 60000;
  const TICKS = [5000, 10000, 30000, MIN, 2 * MIN, 5 * MIN, 10 * MIN, 15 * MIN, 30 * MIN, 60 * MIN, 120 * MIN, 240 * MIN, 480 * MIN, 720 * MIN, 1440 * MIN, 2880 * MIN, 10080 * MIN];
  const tickLabel = (ms) => (ms ? span(ms).replace(/ 0[smh]$/, '') : '0');
  function makeTimeline() {
    const flow = el('div', 'flow'), ticks = el('div', 'ticks num');
    ticks.setAttribute('aria-hidden', 'true');
    flow.append(ticks, el('ol'));
    return flow;
  }
  function drawTimeline(flow, s, picked, now) {
    const all = s.agents.map((a) => range(a, now)).filter(Boolean);
    const from = all.length ? Math.min(...all.map((r) => r[0])) : now;
    const total = Math.max(1000, (all.length ? Math.max(...all.map((r) => r[1])) : now) - from);
    const every = TICKS.find((t) => total / t <= 7) ?? total / 5, marks = [];
    for (let t = 0; t < total * 0.95; t += every) marks.push(t);
    sync(flow.children[0], marks, (t) => t, () => el('span'), (n, t) => { put(n, tickLabel(t)); n.style.left = `${(t / total) * 100}%`; });
    sync(flow.children[1], groups(s, now), (g) => g.key, () => {
      const li = el('li', 'phase');
      li.append(el('h4'), el('ul'));
      return li;
    }, (li, g) => {
      put(li.children[0], g.title);
      sync(li.children[1], g.agents, (a) => a.id, (a) => {
        const item = el('li'), row = el('button', 'ag'), label = el('span', 'n'), lane = el('span', 'lane');
        row.type = 'button';
        row.dataset.agent = a.id;
        row.dataset.testId = `runs-agent-overview-${s.id}-${a.id}`;
        row.onclick = () => go.agent(a.id);
        label.append(el('span', 'slot'), el('span', 'cut'), filesMark());
        lane.setAttribute('aria-hidden', 'true');
        lane.append(el('i'));
        row.append(label, lane, el('span', 'd num'));
        item.append(row);
        return item;
      }, (item, a) => {
        const row = item.firstChild, [label, lane, length] = row.children, [slot, title, files] = label.children;
        const status = statusOf(a), r = range(a, now), bar = lane.firstChild;
        row.className = `ag ${status}`;
        setPicked(row, picked === a.id);
        // Finished is the normal case, so only the others get an icon. The label says it to everyone.
        mark(slot, status === 'done' ? '' : status);
        slot.hidden = status === 'done';
        put(title, nameOf(a));
        const about = `${nameOf(a)}: ${facts(LABELS[status], took(a, now), modelOf(a), a.files ? count(a.files, 'file') : '')}`;
        row.title = a.waitingFor ? `${about}\n${a.waitingFor}` : about;
        set(row, { 'aria-label': about });
        putFiles(files, a);
        put(length, r ? span(r[1] - r[0]) : '');
        bar.hidden = !r;
        if (r) Object.assign(bar.style, { left: `min(${((r[0] - from) / total) * 100}%, calc(100% - 5px))`, width: `calc(${((r[1] - r[0]) / total) * 100}% - 2px)` });
      });
    });
  }

  /* ---------- Canvas ---------- */
  function sessionGraph(s, picked, now) {
    const W = 150, H = 62, GX = 44, GY = 14, nodes = [], wires = [], caps = [];
    const working = mainState(s) === 'running';
    nodes.push({ id: 'root', x: 0, y: -H / 2, w: 110, h: H, cls: `root end${working ? ' running' : ''}`, mark: working ? 'running' : '', text: 'Main session', title: working ? `Main session\n${mainLabel(s)}` : '' });
    let x = 110 + GX, before = ['root'];
    groups(s, now).forEach((g, i) => {
      const top = -(g.agents.length * (H + GY) - GY) / 2, ids = g.agents.map((a) => `a-${a.id}`);
      caps.push({ id: g.key, x, y: top - 25, w: W, text: g.title });
      g.agents.forEach((a, k) => {
        const status = statusOf(a);
        nodes.push({
          id: `a-${a.id}`, x, y: top + k * (H + GY), w: W, h: H, cls: `job ${status}`, mark: status === 'done' ? '' : status, text: nameOf(a), num: a.files || '', numIcon: 'file',
          title: `${nameOf(a)}\n${facts(LABELS[status], took(a, now), modelOf(a), a.files ? count(a.files, 'file') : '')}`,
          testId: `sessions-agent-${s.agents.indexOf(a) + 1}`, attrs: { 'data-agent': a.id, 'aria-expanded': picked === a.id }, onclick: () => go.agent(a.id),
        });
      });
      let from = before;
      // Many to many meets in one point: the main session reads every report, then sends the next step.
      if (before.length > 1 && ids.length > 1) {
        nodes.push({ id: `j${i}`, x: x - GX / 2, y: 0, w: 0, h: 0, point: true });
        before.forEach((b) => wires.push([b, `j${i}`, '']));
        from = [`j${i}`];
      }
      for (const b of from) for (const a of g.agents) wires.push([b, `a-${a.id}`, a.status === 'running' ? 'run' : a.status === 'waiting' ? 'ask' : '']);
      before = ids;
      x += W + GX;
    });
    if (s.waiting) {
      nodes.push({ id: 'ask', x, y: 0, w: 250, auto: true, cls: 'asks', text: s.waitingFor || 'Waiting for your answer' });
      before.forEach((b) => wires.push([b, 'ask', 'ask']));
    } else if (s.status === 'idle') {
      nodes.push({ id: 'end', x, y: -H / 2, w: 110, h: H, cls: 'root end', text: 'Idle' });
      before.forEach((b) => wires.push([b, 'end', '']));
    }
    return { nodes, wires, caps };
  }

  /* ---------- Addresses on this computer, from an untrusted text ---------- */
  // Links, not a call to the server. md.js lets only http and https on localhost or 127.0.0.1 through.
  function drawLocal(list, source, testId) {
    const urls = source.localUrls || [];
    list.hidden = source.hidden || !urls.length;
    sync(list, urls, (url) => url, (url) => {
      const li = el('li'), link = el('a', 'btn soft');
      li.style.maxWidth = '100%';
      link.append(el('span', 'cut', `Open ${url.replace(/^http:\/\//, '').replace(/\/$/, '')}`));
      set(link, { href: url, target: '_blank', rel: 'noopener noreferrer', title: `${url} (new tab)`, 'aria-label': `Open ${url} in a new tab` });
      li.append(link);
      return li;
    }, (li, url, i) => { li.firstChild.dataset.testId = `${testId}-${i + 1}`; });
  }

  /* ---------- The open session ---------- */
  function makeInside(s) {
    const node = el('div', 'inside'), question = el('section', 'question'), result = el('div', 'md result scroll'), local = el('ul', 'local'), tools = el('div', 'tools'), toggle = el('div', 'toggle'), view = el('div'), request = el('details');
    question.append(el('h3'), el('ol'), el('p'));
    set(result, { tabindex: 0, role: 'region', 'aria-label': 'Last answer' });
    set(toggle, { role: 'group', 'aria-label': 'View' });
    for (const mode of MODES) {
      const button = el('button', '', mode[0].toUpperCase() + mode.slice(1));
      button.type = 'button';
      button.dataset.testId = mode === 'canvas' ? 'view-canvas' : `runs-view-${mode}-overview-${s.id}`;
      button.onclick = () => go.mode(mode);
      toggle.append(button);
    }
    const again = el('button', 'btn quiet', 'Continue in new session');
    again.type = 'button';
    again.dataset.testId = `runs-new-session-${s.id.replace(/[^a-zA-Z0-9]+/g, '-')}`;
    again.onclick = () => go.again(s.id);
    const copy = el('button', 'btn quiet', 'Copy resume command'), acts = el('div', 'tool-acts');
    copy.type = 'button';
    copy.dataset.testId = `runs-copy-resume-command-${s.id.replace(/[^a-zA-Z0-9]+/g, '-')}`;
    const id = s.id.replace(/[^a-zA-Z0-9]+/g, '-'), terminal = el('button', 'btn soft', 'Open terminal');
    terminal.type = 'button';
    terminal.dataset.testId = `session-open-terminal-${id}`;
    terminal.onclick = () => go.mode('terminal');
    acts.append(copy, makeResume(`runs-resume-${id}`, s.source === 'codex'), again, makeHere(`session-terminal-here-${id}`), terminal, makeStop(s.id, null, `session-stop-${id}`), makeClose(`session-close-${id}`));
    tools.append(toggle, acts);
    const from = el('p'), link = el('button', 'link');
    link.type = 'button';
    link.dataset.testId = 'sessions-parent';
    from.append(el('span'), link);
    request.append(el('summary', '', 'Your request'), el('p', 'scroll'), from);
    node.append(question, result, local, tools, view, request);
    return node;
  }

  async function copyText(text, what = 'resume command') {
    try {
      await navigator.clipboard.writeText(text);
      toast(`Copied ${what}.`);
    } catch { toast('Could not copy. The browser refused the clipboard.'); }
  }

  // Asks first only if another program may still write to the session.
  function makeResume(testId, codex) {
    let now = null;
    const resume = () => go.resume(now.id);
    const box = makeConfirm([codex ? 'Resume in terminal' : 'Resume', 'Confirm resume', 'Resuming…'], testId, resume), update = box.update;
    const first = box.firstChild, ask = first.onclick;
    const atOnce = async () => { first.disabled = true; await resume(); first.disabled = false; };
    box.classList.add('shut');
    first.className = 'btn quiet';
    box.update = (s) => {
      now = s;
      const elsewhere = s.opened === 'outside' || s.status !== 'idle';
      first.onclick = elsewhere ? ask : atOnce;
      update(!runsHere(s) && !!s.resume, codex ? 'Resume in terminal' : 'Resume', elsewhere ? 'It may still be running outside the app. Two programs would then write to the same session.' : '');
    };
    return box;
  }

  // ctx: mode, picked (agent id), now, project, parent { id, title, listed } or null, info (from /api/session) or null.
  function updateInside(node, s, ctx) {
    const [question, result, local, tools, view, request] = node.children, { picked, now, info, mode } = ctx;
    const stuck = s.agents.find((a) => a.status === 'waiting');
    const asked = s.waiting ? info?.question : null;
    question.hidden = !s.waiting && !stuck;
    if (!question.hidden) {
      const [title, options, hint] = question.children;
      put(title, asked?.text || s.waitingFor || (stuck ? `${nameOf(stuck)}: ${stuck.waitingFor || 'waiting for you'}` : 'Waiting for your answer'));
      sync(options, asked?.options || [], (o, i) => i, () => { const li = el('li'); li.append(el('span', 'num'), el('b'), el('span')); return li; }, (li, o, i) => {
        put(li.children[0], i + 1);
        put(li.children[1], o.label ?? '');
        put(li.children[2], o.description ?? '');
      });
      put(hint, s.terminal ? 'Answer in the terminal here.' : `Answer in the ${ctx.project} terminal.`);
    }
    // A question in plain text is part of the last answer, so that stays in view.
    result.hidden = (s.status !== 'idle' && !s.plainQuestion) || !info?.result;
    if (!result.hidden) md(result, info.result);
    drawLocal(local, result, `runs-open-local-${s.id.replace(/[^a-zA-Z0-9]+/g, '-')}`);

    [...tools.firstChild.children].forEach((b, i) => set(b, { 'aria-pressed': MODES[i] === mode }));
    const alone = !s.agents.length && mode !== 'canvas' && mode !== 'references', shape = alone ? 'alone' : mode;
    if (view.dataset.shape !== shape) {
      view.dataset.shape = shape;
      view.replaceChildren(alone ? el('p', 'empty', 'No sub-agents recorded for this session.')
        : mode === 'steps' ? Object.assign(el('ol', 'steps'), { ariaLabel: 'Flow of steps' })
        : mode === 'timeline' ? makeTimeline()
        // These two are kept while the session is listed, so pan, zoom and filters survive a change of view.
        : mode === 'references' ? (node.refs ??= RefsView.make((id) => go.agent(id), groups)).node
        : (node.canvas ??= makeCanvas({ inList: true })).stage);
    }
    if (shape === 'steps') drawSteps(view.firstChild, s, picked, now);
    if (shape === 'timeline') drawTimeline(view.firstChild, s, picked, now);
    if (shape === 'canvas') node.canvas.draw(sessionGraph(s, picked, now));
    if (shape === 'references') node.refs.update(s);
    const [copy, resume, again, here, terminal, stop, close] = tools.lastChild.children;
    resume.update(s);
    terminal.hidden = !s.terminal;
    stop.update(runsHere(s) && !!s.mainWorking && !s.waiting, 'Stop the main chat');
    close.update(s);
    again.hidden = !s.cwd;
    here.update(s);
    copy.hidden = !s.resume;
    // Set on each draw: the folder can disappear while the row is open.
    copy.onclick = () => copyText(s.resume);

    const [, text, from] = request.children;
    put(text, info?.request || '');
    text.hidden = !info?.request;
    from.hidden = !ctx.parent;
    request.hidden = text.hidden && from.hidden;
    if (ctx.parent) {
      const [label, link] = from.children;
      put(label, ctx.parent.listed ? 'Continued from ' : `Continued from ${ctx.parent.title}`);
      link.hidden = !ctx.parent.listed;
      put(link, ctx.parent.title);
      link.onclick = () => go.session(ctx.parent.id);
    }
  }

  /* ---------- Side panel ---------- */
  const panel = makePanel({ noun: 'sub-agent', testIds: { panel: 'runs-sub-agent', close: 'runs-close', body: 'runs-sub-agent-details' }, onStep: (by) => go.step(by), onClose: () => { viewing = null; asked++; go.closed(); } });
  const meta = el('p', 'num'), extra = el('p', 'num'), why = el('p', 'why');
  panel.head.append(meta, extra, why);
  const part = (title, content) => { const section = el('section'); section.append(el('h3', '', title), content); panel.body.append(section); return section; };
  const input = el('div', 'md'), output = el('div', 'md'), refsBox = el('div'), historyBox = el('div'), used = el('p'), held = el('p', 'num'), heldNote = el('p', 'empty');
  const usedBox = el('div', 'usage-box'), usedNote = el('p', 'empty'), heldPart = part('Context', held);
  heldPart.append(heldNote);
  part('History', historyBox);
  const tokenPart = part('Tokens in total', usedBox);
  tokenPart.append(usedNote);
  part('Input: the brief it received', input);
  const outputPart = part('Output: the report it sent back', output), outputLocal = el('ul', 'local');
  outputPart.append(outputLocal);
  part('References', refsBox);
  const usedPart = part('Skills used', used);

  const putOutput = (text) => { md(output, text); drawLocal(outputLocal, output, 'details-open-local'); };

  let viewing = null, asked = 0, refs = null, history = null; // of the sub-agent in view

  async function details(a) {
    const mine = ++asked;
    try {
      const res = await fetch(`/api/run?id=${encodeURIComponent(a.id)}&session=${encodeURIComponent(viewing.session)}`);
      if (!res.ok) throw new Error(res.status);
      const run = await res.json();
      // Another sub-agent may have been opened while this one was loading.
      if (mine !== asked) return;
      md(input, run.prompt || (run.promptEncrypted
        ? 'Codex encrypted this brief in the local log. The dashboard can’t display its text.'
        : 'No brief recorded.'));
      putOutput(run.report || (a.status === 'waiting' ? 'No report yet: waiting for you.' : a.status === 'running' ? 'No report yet: still running.' : 'No report recorded.'));
      viewing.status = a.status;
    } catch (e) {
      if (mine !== asked) return;
      putOutput(`Could not read this sub-agent (${e.message}). Retrying while this panel is open.`);
      viewing.status = null;
    }
  }

  // This sub-agent's tokens next to its whole step's. A column without data is left out.
  function drawUsage(a, step) {
    const own = RefsView.sumOf([a]), whole = RefsView.sumOf(step.agents);
    const columns = [['This sub-agent', own], [step.key === 'untimed' ? 'All without a start time' : step.title, whole]]
      .filter(([, sum]) => sum.usage)
      .map(([name, sum]) => [sum.open ? `${name} (so far)` : sum.missing ? `${name} (partial)` : name, sum.usage]);
    tokenPart.hidden = !columns.length;
    if (tokenPart.hidden) return;
    const row = (label, value, cls = '') => ({ cls, cells: [label, ...columns.map(([, usage]) => RefsView.exact(value(usage)))] });
    usedBox.replaceChildren(RefsView.table('Token usage', ['Kind', ...columns.map(([name]) => name)], [
      ...RefsView.FIELDS.map(([key, label]) => row(label, (u) => u[key])),
      row('Total', RefsView.all, 'sum'),
    ]));
    put(usedNote, !a.usage ? 'The log of this sub-agent holds no token data.' : whole.missing ? `${step.title} total leaves out ${count(whole.missing, 'sub-agent')} with no token data.` : '');
    usedNote.hidden = !usedNote.textContent;
  }

  const order = (s, now = Date.now()) => groups(s, now).flatMap((g) => g.agents);
  // Shows one sub-agent, or brings the shown one up to date after a poll.
  function showAgent(s, id) {
    const now = Date.now(), list = order(s, now), at = list.findIndex((a) => a.id === id), a = list[at], status = statusOf(a);
    const step = groups(s, now).find((g) => g.agents.includes(a)), fresh = viewing?.session !== s.id || viewing.agent !== id;
    if (fresh) {
      viewing = { session: s.id, agent: id, status: null };
      md(input, 'Loading…');
      putOutput('Loading…');
      // Another sub-agent, named in a row, takes the place of this one. Its row is then gone, and the focus with it.
      refs = RefsView.make((other) => { go.agent(other); panel.body.focus(); }, groups, id);
      refsBox.replaceChildren(refs.node);
      history = HistoryView.make(id, 'details-history');
      historyBox.replaceChildren(history.node);
    }
    put(meta, facts(step.title, LABELS[status], took(a, now), modelOf(a)));
    meta.classList.toggle('running', status === 'running');
    put(extra, facts(a.agentType, a.effort && `effort ${a.effort}`, !s.source && count(a.tools ?? 0, 'tool call')));
    extra.hidden = !extra.textContent;
    why.hidden = status !== 'waiting' || !a.waitingFor;
    put(why, a.waitingFor || '');
    heldPart.hidden = !a.context;
    put(held, RefsView.context(a.context, (n) => `${RefsView.exact(n)}`));
    put(heldNote, a.context ? `Tokens in its last request${a.context.model ? ` to ${a.context.model}` : ''}. The total below adds up all its requests.${a.context.note ? ` ${a.context.note}` : ''}` : '');
    drawUsage(a, step);
    put(used, (a.skills || []).join(', '));
    usedPart.hidden = !a.skills?.length;
    panel.show(at, list.length, nameOf(a));
    if (fresh) panel.body.scrollTop = 0;
    refs.update(s);
    history.update(s, a.status !== 'done' && a.status !== 'stopped');
    // A finished agent's log no longer changes, so it is read only once.
    if (isOpen(a) || a.status !== viewing.status) return details(a);
  }

  return { MODES, panel, order, makeInside, updateInside, showAgent, makeHere, makeClose, makeConfirm, makeId, toolName, openedOf, setup: (handlers) => { go = handlers; } };
})();
