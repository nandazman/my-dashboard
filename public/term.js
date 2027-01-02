// The terminals of the sessions that the server runs: tabs, in each one or several side by side, the screens, a reply
// box and keys. Used by the Sessions page. Where the panes are is in panes.js.
const TermView = (() => {
  const { $, el, put, set, icon } = Dash;
  const nonce = document.currentScript.nonce;
  document.head.append(Object.assign(document.createElement('style'), { textContent: `
  /* Above the list too, as the way back to the tabs. */
  .strip { grid-area: 1 / 2; position: relative; z-index: 3; display: flex; align-items: end; gap: 2px; min-width: 0; padding: 0.45rem 0.75rem 0; background: var(--surface); border-bottom: 1px solid var(--line); }
  .strip > .btn { margin-bottom: 0.2rem; } .strip > .back { flex: none; margin-left: auto; }
  .strip .btn.icon { flex: none; width: 1.9rem; height: 1.9rem; }
  /* Before the tabs are known, only their room. */
  .strip.held { min-height: calc(2.75rem + 2px); } .strip.held > * { visibility: hidden; }
  .tabs { display: flex; gap: 2px; min-width: 0; margin-bottom: -1px; overflow-x: auto; scrollbar-width: none; }
  /* Positioned, so that the strip cuts off the hidden words in it too. */
  .tab { position: relative; display: flex; align-items: center; flex: none; max-width: 15rem; border: 1px solid transparent; border-radius: 7px 7px 0 0; color: var(--muted); }
  .tab .pick { display: flex; align-items: center; gap: 0.5rem; min-width: 0; height: 2.3rem; padding: 0 0.3rem 0 0.75rem; border-radius: 6px; font-weight: 600; }
  .tab .pick:focus-visible, .tab .btn:focus-visible { outline-offset: -2px; }
  .tab .num { color: var(--muted); font-weight: 400; font-size: 0.86rem; }
  .tab .btn.icon { width: 1.5rem; height: 1.5rem; margin-right: 0.35rem; }
  .tab input { width: 11rem; height: 1.8rem; margin: 0.25rem 0.3rem 0.25rem 0.5rem; padding: 0 0.4rem; border: 1px solid var(--done); border-radius: 5px; background: var(--surface); color: var(--text); font: inherit; }
  .tab.on { background: var(--bg); border-color: var(--line) var(--line) var(--bg); color: var(--text); }
  .tab.asks:not(.on) { background: var(--wait-tint); color: var(--text); }
  .tab .mark.waiting { color: var(--wait-edge); }
  .strip > .ends:not(.asks) { display: none; }
  .strip > .ends { position: absolute; inset: 100% 0 auto; padding: 0.7rem 1rem 0.8rem; background: var(--surface); border-bottom: 1px solid var(--line); }
  #tab-menu { position: fixed; inset: auto; margin: 0; min-width: 14rem; max-width: calc(100vw - 1rem); padding: 0.35rem; border: 1px solid var(--line); border-radius: 9px; background: var(--surface); color: var(--text); box-shadow: 0 8px 28px #0003; }
  #tab-menu .btn { display: flex; justify-content: space-between; width: 100%; font-weight: 400; }
  @media (hover: hover) and (pointer: fine) { .tab:not(.on):hover { color: var(--text); } }
  @media (pointer: coarse) { .tab .pick, .tab input { height: 44px; } }
  #pane { --term: #0c0e10; grid-area: 2 / 2; display: flex; flex-direction: column; min-width: 0; min-height: 0; background: var(--bg); }
  #pane > header { position: relative; display: flex; align-items: center; gap: 0.6rem 1rem; padding: 0.8rem 1rem; background: var(--surface); border-bottom: 1px solid var(--line); }
  #pane > header > div { min-width: 0; flex: 1; }
  #pane > header > .shut { flex: none; }
  #pane > .toggle { align-self: flex-start; margin: 0.45rem 0.75rem; }
  #pane h2 { font-size: 1.14rem; line-height: 1.4; font-weight: 600; }
  #pane header p { display: flex; align-items: center; gap: 0.4rem; color: var(--muted); }
  /* Over the terminal, so that asking does not change its size. */
  #pane .shut.asks { position: absolute; inset: 100% 0 auto; z-index: 2; padding: 0.7rem 1rem 0.8rem; background: var(--surface); border-bottom: 1px solid var(--line); }
  .tag { padding: 0 0.4rem; border-radius: 4px; box-shadow: inset 0 0 0 1px var(--done); font-size: 0.86rem; white-space: nowrap; }
  .ask { padding: 0.6rem 1rem; background: var(--wait-tint); border-bottom: 1px solid var(--line); font-weight: 600; overflow-wrap: anywhere; }
  .screen { position: relative; flex: 1; min-height: 0; margin: 0; padding: 0.7rem 0.4rem 0.7rem 0.9rem; background: var(--term); color-scheme: dark; }
  .screen > div { height: 100%; }
  .area { position: relative; flex: 1; min-height: 0; }
  .one { position: absolute; inset: 0; display: flex; flex-direction: column; min-width: 0; }
  .one > header, .bar > .to { display: none; }
  .screen > div.held { overflow: auto; }
  .screen > div.held .xterm { width: max-content; min-width: 100%; }
  /* A touch drag scrolls the buffer through the shim below; the browser must not pan it away. */
  .screen > div:not(.held) .xterm { touch-action: pan-x pinch-zoom; }
  .screen .jump { position: absolute; right: 1.6rem; bottom: 1.1rem; z-index: 2; background: var(--surface); box-shadow: inset 0 0 0 1px var(--line), 0 2px 8px #0008; }
  .screen:focus-within { outline: 2px solid var(--accent); outline-offset: -2px; }
  .composer { padding: 0.7rem 1rem 0.8rem; background: var(--surface); border-top: 1px solid var(--line); }
  .composer .note { margin-bottom: 0.55rem; color: var(--muted); font-size: 0.93rem; }
  /* Beside a keyboard the terminal itself takes the typing. */
  .reply { display: none; gap: 0.5rem; align-items: flex-end; }
  @media (max-width: 760px), (pointer: coarse) { .reply { display: flex; } .reply + .bar { margin-top: 0.55rem; } }
  .reply textarea { flex: 1; min-width: 0; field-sizing: content; min-height: 2.6rem; max-height: 8rem; resize: none; padding: 0.5rem 0.65rem; border: 1px solid var(--done); border-radius: 6px; background: var(--surface); color: inherit; font: inherit; }
  .reply textarea:disabled { opacity: 0.55; }
  .reply .btn { height: 2.6rem; }
  .keys { display: flex; flex-wrap: wrap; gap: 0.35rem; }
  .keys .btn { min-width: 3rem; font-weight: 400; box-shadow: inset 0 0 0 1px var(--line); background: var(--bg); }
  .keys .btn.risk { margin-left: auto; color: var(--danger); box-shadow: inset 0 0 0 1px var(--danger); }
  .keys .btn.stop { color: var(--danger); box-shadow: inset 0 0 0 1px var(--danger); }
  /* Several panes: each has a header of its own, and the bar below serves the one in use. */
  .many > header, .many > .toggle { display: none !important; }
  .many .area { margin: 3px; }
  .many .one { inset: auto; border: 1px solid var(--line); border-radius: 8px; overflow: hidden; background: var(--term); }
  .many .one.asking { border-color: var(--wait-edge); }
  .many .one.now { border-color: var(--accent); }
  .many .one.now:focus-within { box-shadow: 0 0 0 1px var(--accent); }
  .many .screen:focus-within { outline: 0; }
  .many .one > header { display: flex; align-items: center; gap: 0.5rem; flex: none; height: 2.4rem; padding: 0 0.35rem 0 0.7rem; background: var(--surface); border-bottom: 1px solid var(--line); }
  #pane .one h2 { flex: 0 1 auto; min-width: 2rem; font-size: 1rem; }
  .one .where { flex: 1 1 0; min-width: 0; color: var(--muted); font-size: 0.93rem; }
  .pane-acts { display: flex; flex: none; }
  .many .one { container-type: inline-size; } @container (max-width: 24rem) { .one > header :is(.tag, .where) { display: none; } .pane-acts { margin-left: auto; } }
  .pane-acts .btn.icon { width: 1.9rem; height: 1.9rem; }
  .one > .shut:not(.asks) { display: none; }
  #pane .one > .shut.asks { inset: 0 0 auto; max-height: 100%; overflow: auto; }
  #pane.many .one > .shut.asks { top: 2.4rem; max-height: calc(100% - 2.4rem); }
  .line { position: absolute; border-radius: 3px; touch-action: none; }
  .line::after { content: ""; position: absolute; inset: 0 calc(-1 * var(--over)); --over: 3px; }
  .line.upright { width: 6px; cursor: col-resize; } .line.level { height: 6px; cursor: row-resize; }
  .line.level::after { inset: calc(-1 * var(--over)) 0; }
  .line:is(:hover, :focus-visible, :active) { background: var(--accent); outline: 0; }
  @media (pointer: coarse) { .line::after { --over: 10px; } }
  .choose { flex: 1; min-height: 0; overflow: auto; display: grid; align-content: safe center; justify-content: safe center; grid-template-columns: minmax(0, 24rem); gap: 0.4rem; padding: 1rem; background: var(--bg); }
  .choose > p { margin-bottom: 0.4rem; color: var(--muted); }
  .choose .btn { justify-content: flex-start; width: 100%; min-width: 0; }
  .choose .btn:not(.main) { background: var(--surface); box-shadow: inset 0 0 0 1px var(--line); }
  .choose summary { list-style: none; cursor: pointer; } .choose summary::-webkit-details-marker { display: none; }
  .choose summary svg { margin-left: auto; color: var(--muted); } .choose details[open] > summary svg { transform: rotate(180deg); }
  .choose ul { display: grid; gap: 0.3rem; margin-top: 0.3rem; } .choose li { min-width: 0; }
  .choose li .btn { font-weight: 400; } .choose li .num { margin-left: auto; flex: none; max-width: 50%; color: var(--muted); font-size: 0.86rem; }
  .many .composer { position: relative; padding: 0.55rem 0.75rem; }
  .many .bar { display: flex; flex-wrap: wrap; align-items: center; gap: 0.35rem 0.5rem; }
  .many .bar > .to { display: block; flex: 0 1 auto; max-width: 20rem; color: var(--muted); } .bar > .to b { color: var(--text); font-weight: 600; }
  .many .bar > .keys { flex: 1 1 auto; }
  #pane.many .composer .shut.asks { inset: auto 0 100%; border-top: 1px solid var(--line); }
  /* The terminal takes the place of the list. */
  body.split #body { display: none; }
  /* On a phone the session and the tabs take the whole screen. */
  @media (max-width: 760px) {
    .strip { grid-area: 2 / 1; padding: 0.35rem 0.75rem 0; } #pane { grid-area: 3 / 1; }
    .strip > .back .long { display: none; } .strip > .back { padding: 0 0.4rem; }
    body.split { height: 100dvh; padding: env(safe-area-inset-top) env(safe-area-inset-right) env(safe-area-inset-bottom) env(safe-area-inset-left); background: var(--surface); }
    body.split > .top { display: none; }
    #pane .divide { display: none; }
    #pane > header { gap: 0.5rem; padding: 0.6rem 0.75rem; } #pane h2 { font-size: 1.07rem; } #pane header p { flex-wrap: wrap; row-gap: 0.1rem; font-size: 0.93rem; }
    .screen { padding: 0.5rem 0.2rem 0.5rem 0.6rem; }
    .composer { padding: 0.6rem 0.75rem 0.7rem; }
    .reply textarea { min-height: 44px; font-size: 16px; } .reply .btn { height: 44px; }
    .keys { display: grid; grid-template-columns: repeat(4, 1fr); } .keys .btn { height: 44px; min-width: 0; } .keys .btn.risk { margin: 0; }
    .keys .btn.stop { grid-column: 1 / -1; }
  }
  /* The buttons go below the title, which would have no room beside them. */
  @media (max-width: 30rem) { #pane > header { flex-wrap: wrap; } #pane > header > div:not(.shut) { flex-basis: 100%; } }
` }));

  // Loaded with the first terminal: the library is large.
  let library;
  const script = (src) => new Promise((done, failed) => {
    document.head.append(Object.assign(document.createElement('script'), { src, nonce, onload: done, onerror: () => failed(new Error(`${src} did not load`)) }));
  });
  async function load() {
    const [css] = await Promise.all([fetch('/vendor/xterm.css').then((r) => r.text()), script('/vendor/xterm.js'), script('/vendor/addon-fit.js')]);
    document.head.append(Object.assign(document.createElement('style'), { textContent: css }));
  }

  const KEYS = [['Enter', 'Enter', '\r'], ['Esc', 'Esc', '\x1b'], ['Tab', 'Tab', '\t'], ['←', 'Left arrow', 'D'], ['↑', 'Up arrow', 'A'], ['↓', 'Down arrow', 'B'], ['→', 'Right arrow', 'C'], ['Ctrl+C', 'Ctrl+C', '\x03']];

  /* ---------- The parts around the screens ---------- */
  let go = {}; // back(), open(), empty(), details(), stop(), end(), focus(), here(), fresh(), say(), changed()
  const pane = el('section');
  pane.id = 'pane';
  pane.hidden = true;
  pane.dataset.testId = 'session-terminal';
  set(pane, { 'aria-labelledby': 'pane-title' });
  const head = el('header'), names = el('div'), title = el('h2', 'cut'), line = el('p'), tag = el('span', 'tag'), sid = RunsDraw.makeId('session-copy-id'), where = el('span', 'cut');
  title.id = 'pane-title';
  tag.translate = false;
  line.append(tag, sid, where);
  names.append(title, line);
  const button = (className, text, testId, act) => {
    const b = el('button', className, text);
    b.type = 'button';
    b.dataset.testId = testId;
    b.onclick = act;
    return b;
  };
  // hint: also the name, for a button that is only an icon.
  const iconButton = (className, name, hint, testId, act) => {
    const b = button(`btn icon ${className}`, '', testId, act);
    b.append(icon(name));
    b.title = hint;
    set(b, { 'aria-label': hint });
    return b;
  };
  const RIGHT = 'Split right (Alt+Shift++)', DOWN = 'Split down (Alt+Shift+−)';
  const back = button('btn quiet back', '', 'session-back', () => go.back());
  back.append(icon('left'), el('span', 'long', 'All sessions'));
  back.title = 'Back to sessions';
  set(back, { 'aria-label': 'All sessions' });
  const showDetails = button('btn quiet', 'Details', 'session-details', () => go.details('steps'));
  showDetails.title = 'Steps, timeline, canvas and references';
  const details = el('div', 'toggle');
  set(details, { role: 'group', 'aria-label': 'Session views' });
  for (const mode of RunsDraw.MODES) {
    details.append(button('', mode[0].toUpperCase() + mode.slice(1), `terminal-view-${mode}`, () => go.details(mode)));
  }
  const here = RunsDraw.makeHere('session-terminal-here');
  const splitRight = iconButton('divide', 'columns', RIGHT, 'session-split-right', () => split(at, 'row')), splitDown = iconButton('divide', 'rows', DOWN, 'session-split-down', () => split(at, 'column'));
  let shut = el('div'); // Close session, made again for each terminal
  head.append(names, showDetails, here, splitRight, splitDown, shut);
  const area = el('div', 'area'), lines = el('div');
  area.append(lines);
  const composer = el('div', 'composer'), note = el('p', 'note'), form = el('form', 'reply'), bar = el('div', 'bar'), to = el('p', 'to cut'), keys = el('div', 'keys');
  to.append('Keys go to ', el('b'));
  note.setAttribute('role', 'status');
  const label = el('label', 'sr', 'Reply'), reply = el('textarea'), submit = el('button', 'btn main', 'Send');
  label.htmlFor = reply.id = 'reply';
  Object.assign(reply, { rows: 1, autocomplete: 'off', placeholder: 'Reply to this session…' });
  reply.dataset.testId = 'session-reply';
  submit.type = 'submit';
  submit.dataset.testId = 'session-send';
  form.append(label, reply, submit);
  set(keys, { role: 'group', 'aria-label': 'Terminal keys' });
  for (const [text, name, data] of KEYS) {
    const b = button(`btn${text === 'Ctrl+C' ? ' risk' : ''}`, text, `key-${name.toLowerCase().replace(/[^a-z]+/g, '-')}`, () => (/[A-D]/.test(data) ? now?.arrow(data) : now?.type(data)));
    b.translate = false;
    set(b, { 'aria-label': name });
    keys.append(b);
  }
  // Claude: a sub-agent is stopped with x while it is selected in the list below the prompt (anywhere else x is
  // typed), or with Esc while it is viewed. So the screen says which key is safe to send. Otherwise, and for
  // opencode, the server stops the main turn, or says why not.
  const STOP = {
    codex: ['Stop turn', 'Interrupt the current Codex turn'],
    claude: ['Stop agent', 'Stop the selected sub-agent, or else the main chat'],
    opencode: ['Stop turn', 'Stop the running turn and its sub-agents'],
  };
  const stop = button('btn stop', '', 'key-stop', () => {
    if (!now?.open()) return;
    if (session.terminal.tool === 'claude') {
      const foot = now.foot();
      if (/· x to stop/.test(foot)) return now.type('x');
      if (/· esc to stop/.test(foot)) return now.type('\x1b');
    }
    const mine = now;
    go.stop().then((text) => { if (now === mine) say(text); });
  });
  keys.append(stop);
  // Focus stays where it was, so a phone keyboard stays open.
  keys.onpointerdown = (e) => e.preventDefault();
  bar.append(to, keys);
  composer.append(note, form, bar);
  pane.append(head, details, area, composer);

  /* ---------- The tabs ---------- */
  const strip = el('div', 'strip'), tabList = el('ul', 'tabs'), menu = el('div');
  strip.hidden = true;
  strip.dataset.testId = 'tabs';
  set(tabList, { 'aria-label': 'Terminal tabs' });
  menu.id = 'tab-menu';
  menu.popover = 'auto';
  const add = iconButton('', 'plus', 'New tab', 'tab-new', () => {});
  add.setAttribute('popovertarget', menu.id);
  const newShell = button('btn', '', 'tab-new-shell', () => { menu.hidePopover(); go.here(source()); });
  const newEmpty = button('btn', 'Empty tab, choose later', 'tab-new-empty', () => { menu.hidePopover(); addTab(); });
  newShell.append(el('span', 'cut'), el('kbd', '', 'T'));
  set(newShell.lastChild, { 'aria-hidden': 'true' });
  menu.append(newShell, newEmpty);
  menu.addEventListener('beforetoggle', (e) => {
    if (e.newState !== 'open') return;
    const s = source(), at = add.getBoundingClientRect();
    newShell.hidden = !s;
    if (s) put(newShell.firstChild, `Terminal in ${about.where(s)}`);
    Object.assign(menu.style, { left: `${Math.max(8, Math.min(at.left, innerWidth - 15 * parseFloat(getComputedStyle(document.documentElement).fontSize)))}px`, top: `${at.bottom + 4}px` });
  });
  let drawn = []; // the tabs in the strip
  let inView = null; // the open one and the sizes when it was last scrolled into view
  let ending = null; // the id of the tab that asks before it closes
  const ends = RunsDraw.makeConfirm(['Close tab', 'Confirm close', 'Closing…'], 'tab-close', async () => { const tab = drawn.find((t) => t.id === ending); if (tab) await closeTab(tab); });
  ends.classList.add('ends');
  ends.addEventListener('click', (e) => { if (e.target.dataset.testId === 'tab-close-cancel') itemOf(ending)?.querySelector('.btn.icon').focus(); });
  strip.append(tabList, add, menu, back, ends);

  const last = new Map(); // by tab: the pane that was in use
  let recent = null; // the terminal that was in use last, also after an empty tab came
  const itemOf = (id) => [...tabList.children].find((li) => li.tab.id === id);
  const sessionsOf = (tab) => Panes.leaves(tab.root).map((p) => about.of(p.terminal)).filter(Boolean);
  // Whose folder a new shell gets.
  const source = () => session ?? about.of(recent) ?? about.current;
  const endedOf = (s) => shown.get(s.terminal.id)?.ended ?? s.terminal.exited; // null while it runs
  // The same as in the sidebar.
  const stateOf = (s) => (endedOf(s) !== null ? 'stopped' : s.waiting || s.status === 'waiting' ? 'waiting' : Dash.working(s) ? 'running' : 'idle');
  // The most urgent first: a tab has the state of its first match.
  const TAB_STATES = { waiting: 'waiting for you', running: 'working', idle: 'idle', stopped: 'ended' };

  function makeTab({ id }) {
    const li = el('li', 'tab'), key = id.slice(0, 8) || 'unsaved';
    const pick = button('pick', '', `tab-${key}`, () => openTab(li.tab));
    pick.append(el('span', 'slot'), el('span', 'cut'), el('span', 'num'), el('span', 'sr'));
    pick.ondblclick = () => rename(li);
    pick.onkeydown = (e) => { if (e.key === 'F2') { e.preventDefault(); rename(li); } };
    set(pick, { 'aria-keyshortcuts': 'F2' });
    li.append(pick, iconButton('', 'close', '', `tab-close-${key}`, () => askClose(li.tab)));
    return li;
  }

  function drawTabs() {
    const all = Panes.tabs();
    // A terminal in no tab, as when another window took it out: it shows like a tab until the user leaves it.
    drawn = session && !tabId ? [...all, { id: '', name: about.where(session), root }] : all;
    strip.classList.remove('held');
    strip.hidden = !drawn.length;
    back.hidden = pane.hidden;
    Dash.sync(tabList, drawn, (tab) => tab.id, makeTab, (li, tab) => {
      const [pick, shut] = li.querySelectorAll(':scope > button'), [slot, name, count, words] = pick.children, inside = sessionsOf(tab);
      const states = inside.map(stateOf), state = Object.keys(TAB_STATES).find((x) => states.includes(x)) ?? '', panes = Panes.leaves(tab.root).length;
      const on = !pane.hidden && tab.id === (tabId ?? '');
      li.tab = tab;
      li.className = `tab${on ? ' on' : ''}${state === 'waiting' ? ' asks' : ''}`;
      if (on) set(pick, { 'aria-current': 'true' }); else pick.removeAttribute('aria-current');
      Dash.mark(slot, state);
      put(name, tab.name);
      put(count, panes > 1 ? panes : '');
      count.hidden = panes < 2;
      put(words, [panes > 1 && 'panes', state ? TAB_STATES[state] : 'empty'].filter(Boolean).join(', '));
      pick.title = [tab.name, ...inside.map((s) => `${about.title(s)} (${RunsDraw.toolName(s)})`), 'Double-click or F2 to rename'].join('\n');
      shut.title = 'Close this tab. Sessions go on, shells end (asks first).';
      set(shut, { 'aria-label': `Close tab ${tab.name}` });
    });
    // Into view when it is chosen or when a size changes, but not after the user scrolled the strip.
    const open = $('.on', tabList), sizes = open && `${open.tab.id} ${open.offsetWidth} ${tabList.clientWidth}`;
    if (sizes && sizes !== inView) open.scrollIntoView({ block: 'nearest', inline: 'nearest' });
    inView = sizes;
    const tab = ending !== null && drawn.find((t) => t.id === ending);
    if (!tab) return ends.update(false, 'Close tab');
    const { shells, others } = insideOf(tab);
    ends.update(true, `Close tab ${tab.name}`, [`Close “${tab.name}”? This ends ${Dash.count(shells.length, 'shell')} and what ${shells.length === 1 ? 'it' : 'they'} started.`, others.length === 1 ? `“${about.title(others[0])}” goes on.` : others.length && `${others.length} sessions go on.`].filter(Boolean).join(' '));
  }

  function openTab(tab) {
    const panes = Panes.leaves(tab.root), p = panes.find((x) => x.id === last.get(tab.id) && about.of(x.terminal)) ?? panes.find((x) => about.of(x.terminal));
    if (p) go.open(about.of(p.terminal).id); else go.empty(tab.id);
    focus();
  }

  function addTab() {
    if (Panes.tabs().length >= Panes.MOST) return go.say(`There is room for ${Panes.MOST} tabs. Close one first.`);
    const id = crypto.randomUUID();
    Panes.change(Panes.make.tab(id, crypto.randomUUID(), null, Panes.UNNAMED));
    openTab(Panes.tab(id));
  }

  // Gives the terminal that the user opened a tab, if it is in none.
  function adopt() {
    if (!session || tabId || Panes.tabs().length >= Panes.MOST) return;
    Panes.change(Panes.make.tab(crypto.randomUUID(), crypto.randomUUID(), session.terminal.id, about.where(session)));
  }

  function rename(li) {
    if ($('input', li)) return;
    if (!li.tab.id) { adopt(); li = itemOf(tabId); if (!li) return; }
    const { id, name } = li.tab, pick = $('.pick', li), input = el('input');
    Object.assign(input, { value: name, maxLength: 80, autocomplete: 'off', spellcheck: false });
    input.dataset.testId = `tab-name-${id.slice(0, 8)}`;
    set(input, { 'aria-label': 'Tab name' });
    let done = false;
    const end = (save) => {
      if (done) return;
      done = true;
      const text = input.value.trim();
      input.remove();
      pick.hidden = false;
      if (save && text && text !== name) Panes.change(Panes.make.rename(id, text));
    };
    input.onblur = () => end(true);
    input.onkeydown = (e) => {
      e.stopPropagation();
      if (e.isComposing || !['Enter', 'Escape'].includes(e.key)) return;
      e.preventDefault();
      end(e.key === 'Enter');
      pick.focus();
    };
    pick.hidden = true;
    li.prepend(input);
    input.select();
    input.focus();
  }

  function insideOf(tab) {
    const all = sessionsOf(tab).filter((s) => endedOf(s) === null), shell = (s) => s.terminal.tool === 'shell';
    return { shells: all.filter(shell), others: all.filter((s) => !shell(s)) };
  }
  function askClose(tab) {
    if (!insideOf(tab).shells.length) return closeTab(tab);
    ending = tab.id;
    drawTabs();
    ends.firstChild.click();
  }
  async function closeTab(tab) {
    const { shells, others } = insideOf(tab);
    ending = null;
    if (shells.length && !await go.end(shells)) return;
    if (!pane.hidden && tab.id === (tabId ?? '')) leaveTab();
    if (tab.id) Panes.change(Panes.make.close(tab.id));
    if (others.length) go.say(others.length === 1 ? `“${about.title(others[0])}” goes on. Find it under Active now.` : `${others.length} sessions go on. Find them under Active now.`);
    if (!pane.hidden) focus(); else ($('.pick', tabList) ?? $('#body')).focus({ preventScroll: true });
  }
  // To the tab beside it, or to the list.
  function leaveTab() {
    const at = drawn.findIndex((t) => t.id === (tabId ?? '')), next = drawn[at + 1] ?? drawn[at - 1];
    if (next) openTab(next); else go.back();
  }

  /* ---------- One terminal ---------- */
  // As in the styles: only here is the reply box shown, and only the pane in use.
  const boxed = matchMedia('(max-width: 760px), (pointer: coarse)'), phone = matchMedia('(max-width: 760px)');
  const SMALLEST_FONT = 8; // below this a phone shows a part and scrolls sideways
  const fontSize = () => (phone.matches ? 12 : 14);
  const encoder = new TextEncoder();
  let hint = '', hintTimer = 0;
  function say(text) {
    clearTimeout(hintTimer);
    hint = text;
    if (text) hintTimer = setTimeout(() => say(''), 8000);
    drawState();
  }

  // The header of a pane, shown when there are several.
  function makeHead(node, key) {
    const top = el('header'), slot = el('span', 'slot'), name = el('h2', 'cut'), kind = el('span', 'tag'), place = el('span', 'where cut'), acts = el('span', 'pane-acts');
    const id = (what) => `pane-${what}-${key.slice(0, 8)}`;
    kind.translate = false;
    const zoom = iconButton('', 'zoom', '', id('zoom'), () => { const p = node.pane; zoomed = zoomed === p.id ? null : p.id; if (p.id === at.id) draw(); else select(p, zoomed); focus(); });
    const close = iconButton('', 'close', '', id('close'), () => node.close(false));
    acts.append(iconButton('', 'columns', RIGHT, id('split-right'), () => split(node.pane, 'row')), iconButton('', 'rows', DOWN, id('split-down'), () => split(node.pane, 'column')), zoom, close);
    top.append(slot, name, kind, place, acts);
    top.onclick = (e) => { if (!e.target.closest('button')) focus(); };
    node.append(top);
    node.focusClose = () => close.focus();
    return (state, text, tool, folder, closeHint) => {
      Dash.mark(slot, state);
      put(name, text);
      name.title = text;
      set(node, { 'aria-label': text });
      put(kind, tool);
      kind.hidden = !tool;
      put(place, folder);
      const on = zoomed === node.pane.id, zoomHint = on ? 'Show all panes' : 'Show only this pane';
      zoom.title = zoomHint;
      set(zoom, { 'aria-label': zoomHint, 'aria-pressed': on });
      close.title = closeHint;
      set(close, { 'aria-label': closeHint });
    };
  }

  function makeTerm(id) {
    const node = el('section', 'one'), drawHead = makeHead(node, id), ask = el('p', 'ask');
    ask.setAttribute('role', 'status');
    // Not a .scroll: the screen itself never overflows, and overscroll-behavior would trap the
    // wheel on the padding around the terminal instead of letting it through to the page.
    const screen = el('div', 'screen');
    // Shown only while the buffer is scrolled up, over the bottom-right corner of the screen.
    const jump = button('btn icon jump', '', 'terminal-jump-to-bottom', () => {
      term?.scrollToBottom();
      // Not on a phone, where focusing the terminal opens the keyboard.
      if (!matchMedia('(pointer: coarse)').matches) term?.focus();
    });
    jump.append(icon('chev'));
    jump.hidden = true;
    set(jump, { 'aria-label': 'Scroll to bottom' });
    const jumpShow = () => { jump.hidden = !term || term.buffer.active.viewportY >= term.buffer.active.baseY; };
    // Asks before the pane of a shell closes, as that ends the shell.
    const end = RunsDraw.makeClose(`pane-close-shell-${id.slice(0, 8)}`, true);
    let byKey = false; // asked with Ctrl+Shift+W: then the focus goes back to the terminal
    end.addEventListener('click', (e) => { if (e.target.dataset.testId?.endsWith('-cancel')) { if (byKey) focus(); else node.focusClose(); } });
    node.append(end, ask, screen);

    let wants = false; // the focus, once the terminal is there
    let term = null, fit = null, socket = null, watch = null, gone = false;
    // held: a real terminal shows the session (through dash), so it keeps that terminal's size.
    let held = false;
    let live = false, problem = 'Connecting…', ended = null, timer = 0, asked = '';
    const open = () => live && ended === null && socket?.readyState === WebSocket.OPEN;
    // Queries inside a replay were answered long ago; answering again would type into the program.
    const type = (data) => { if (open()) socket.send(encoder.encode(data)); };
    const runningShell = () => { const t = about.of(id)?.terminal; return t?.tool === 'shell' && t.exited === null && ended === null; };
    node.close = (key) => { byKey = key; if (runningShell()) end.firstChild.click(); else close(node.pane); };

    // The server gives the terminal the size of the client that typed or changed last, and tells all of them.
    function offerSize() {
      if (!live || !term || !screen.clientWidth) return;
      if (held) return shrink();
      if (term.options.fontSize !== fontSize()) term.options.fontSize = fontSize();
      const size = fit.proposeDimensions();
      if (!size || !(size.cols >= 2 && size.rows >= 2)) return;
      const text = `resize ${size.cols} ${size.rows}`;
      if (text !== asked && socket?.readyState === WebSocket.OPEN) socket.send(asked = text);
    }

    // The largest text at which the whole width and height of the session still fit.
    function shrink() {
      for (let px = fontSize(); px >= SMALLEST_FONT; px--) {
        term.options.fontSize = px;
        const fits = fit.proposeDimensions();
        if (fits && fits.cols >= term.cols && fits.rows >= term.rows) break;
      }
    }
    function hold(on) {
      held = on;
      screen.firstChild?.classList.toggle('held', on);
      asked = '';
      offerSize();
    }

    function connect(id, again) {
      clearTimeout(timer);
      const mine = socket = new WebSocket(`${location.origin.replace(/^http/, 'ws')}/ws?terminal=${encodeURIComponent(id)}`, ['terminal', $('meta[name="open-token"]').content]);
      mine.binaryType = 'arraybuffer';
      // ponytail: a retry keeps the buffer and the scroll position and skips the replay, which
      // would only repeat what is already there. Output made while disconnected is lost until the
      // program writes again; a replay offset in the protocol is the upgrade if that ever matters.
      let skip = !!again;
      mine.onopen = () => { if (socket === mine) { if (!again) term.reset(); hold(false); } };
      mine.onmessage = ({ data }) => {
        if (socket !== mine) return;
        if (typeof data !== 'string') { if (!skip) term.write(new Uint8Array(data)); return; }
        const [what, ...rest] = data.split(' '), [a, b] = rest.map(Number);
        if (what === 'live') skip = false;
        if (skip && what === 'replay') return;
        // A callback runs after the writes before it and before the next one.
        if (what === 'replay' || what === 'size') term.write('', () => { if (socket === mine) { term.resize(a, b); if (held) offerSize(); } });
        if (what === 'dash') term.write('', () => { if (socket === mine) hold(a === 1); });
        if (what === 'live') {
          term.write('', () => {
            if (socket !== mine) return;
            term.resize(a, b);
            live = true;
            problem = '';
            offerSize();
            drawState();
          });
        }
        if (what === 'exit') { ended = a; drawState(); }
        // The pane is for the agent now, or for the shell again. Not only at the next poll, as the user types on.
        if (what === 'agent' || (what === 'exit' && about.of(id)?.terminal.shell)) go.changed();
      };
      mine.onclose = () => {
        if (socket !== mine) return;
        live = false;
        if (ended !== null) return;
        problem = 'Disconnected. Trying again…';
        drawState();
        timer = setTimeout(() => connect(id, true), 1000);
      };
    }

    async function enter() {
      try {
        await (library ??= load());
      } catch (e) {
        library = null;
        if (gone) return;
        problem = `The terminal did not load (${e.message}). Reload the page.`;
        return drawState();
      }
      if (gone) return;
      const box = el('div');
      screen.append(box, jump);
      term = new Terminal({
        fontFamily: '"Cascadia Mono", "Cascadia Code", Consolas, "Roboto Mono", monospace',
        fontSize: fontSize(),
        scrollback: 5000,
        theme: { background: '#0c0e10', foreground: '#d8dde3' },
        // The ConPTY in vendor/conpty expects the terminal to reflow lines on a resize, as Windows does
        // from build 21376 on. This is about that ConPTY, not about the Windows version.
        // It wraps the line of the cursor again too, which a shell on Linux draws again by itself. Without the
        // second option that line loses its end each time a split makes the terminal narrower.
        ...(document.documentElement.dataset.os === 'windows' && { windowsPty: { backend: 'conpty', buildNumber: 21376 }, reflowCursorLine: true }),
      });
      fit = new FitAddon.FitAddon();
      term.loadAddon(fit);
      term.open(box);
      set(term.textarea, { 'aria-label': boxed.matches ? 'Terminal. F6 goes to the reply box.' : 'Terminal. F6 goes to the keys below.' });
      if (wants && now?.node === node && !$('input', tabList)) focus();
      term.onData(type);
      term.onBinary((data) => { if (open()) socket.send(Uint8Array.from(data, (c) => c.charCodeAt(0))); });
      term.attachCustomKeyEventHandler((e) => {
        const key = e.ctrlKey && !e.altKey && !e.shiftKey ? e.key.toLowerCase() : '';
        // Tab belongs to the program, so there has to be another way out for the keyboard.
        if (e.key === 'F6') { if (e.type === 'keydown') (boxed.matches ? reply : keys.firstChild).focus(); e.preventDefault(); return false; }
        // The browser pastes, and copies what is selected.
        return !(key === 'v' || (key === 'c' && term.hasSelection()));
      });
      term.onScroll(jumpShow);
      term.onResize(jumpShow);
      // The vendored xterm never calls Gesture.addTarget, so a touch drag does not scroll it, and
      // it turns shift+wheel into horizontal scroll, which is hidden here. Both are done from outside.
      const cell = () => term.element.querySelector('.xterm-screen').clientHeight / term.rows || 20;
      let drag = null, wheelRest = 0;
      term.element.addEventListener('pointerdown', (e) => {
        // Held mode scrolls the wrapper natively; the scrollbar slider keeps its own drag.
        if (e.pointerType !== 'touch' || drag || held || e.target.closest('.scrollbar')) return;
        drag = { id: e.pointerId, y: e.clientY, cell: cell() };
      });
      term.element.addEventListener('pointermove', (e) => {
        if (!drag || e.pointerId !== drag.id) return;
        const steps = Math.trunc((drag.y - e.clientY) / drag.cell);
        if (!steps) return;
        e.preventDefault();
        term.scrollLines(steps);
        drag.y -= steps * drag.cell;
      });
      const endDrag = (e) => { if (drag && e.pointerId === drag.id) drag = null; };
      term.element.addEventListener('pointerup', endDrag);
      term.element.addEventListener('pointercancel', endDrag);
      // Capture, so the wheel is decided before the vendored handlers; they skip a prevented event.
      box.addEventListener('wheel', (e) => {
        if (!term || e.ctrlKey || !e.deltaY) return;
        const dy = e.deltaMode === 1 ? e.deltaY * cell() : e.deltaY;
        if (e.shiftKey) {
          e.preventDefault();
          e.stopPropagation();
          wheelRest += dy / cell();
          const lines = Math.trunc(wheelRest);
          if (lines) { term.scrollLines(lines); wheelRest -= lines; }
          return;
        }
        // Held and taller than the app: at the buffer's edge the wheel goes to the wrapper.
        if (held && !e.altKey && box.scrollHeight > box.clientHeight) {
          const b = term.buffer.active;
          if (e.deltaY > 0 ? b.viewportY >= b.baseY : b.viewportY <= 0) {
            e.preventDefault();
            e.stopPropagation();
            box.scrollTop += dy;
          }
        }
      }, { capture: true, passive: false });
      watch = new ResizeObserver(() => { clearTimeout(watch.wait); watch.wait = setTimeout(offerSize, 100); });
      watch.observe(screen);
      connect(id);
    }
    enter();

    return {
      node, open, type,
      get live() { return live; }, get problem() { return problem; }, get ended() { return ended; },
      draft: '',
      arrow: (letter) => type((term?.modes.applicationCursorKeysMode ? '\x1bO' : '\x1b[') + letter),
      // The last lines of the live screen, where Claude says what its keys do.
      foot() {
        const buffer = term.buffer.active;
        return Array.from({ length: term.rows }, (_, i) => buffer.getLine(buffer.baseY + i)?.translateToString(true).trim())
          .filter(Boolean).slice(-20).join('\n');
      },
      // As one paste, so that a line break inside does not send the first half.
      send(text) {
        term.paste(text);
        const mine = socket;
        setTimeout(() => { if (socket === mine) type('\r'); }, 100);
      },
      focus() {
        wants = !boxed.matches && !term;
        if (boxed.matches) reply.focus(); else term?.focus();
      },
      draw() {
        const s = about.of(id);
        // Another window can place a terminal before this page has read of it.
        if (!s) return drawHead('idle', 'Terminal', '', '', 'Remove this pane');
        const over = (ended ?? s.terminal.exited) !== null, waits = s.waiting && !over;
        drawHead(stateOf(s), about.title(s), RunsDraw.toolName(s), [about.where(s), over && 'ended'].filter(Boolean).join(' · '),
          over ? 'Remove this pane' : s.terminal.tool === 'shell' ? 'Close this pane and its shell (asks first)' : 'Remove this pane. The session goes on.');
        node.classList.toggle('asking', !!waits);
        ask.hidden = !waits;
        put(ask, waits ? `${s.waitingFor || 'Waiting for your answer'} · Answer with the keys below.` : '');
        end.update(s);
      },
      leave() {
        gone = true;
        clearTimeout(timer);
        clearTimeout(watch?.wait);
        watch?.disconnect();
        const old = socket;
        socket = null;
        old?.close();
        term?.dispose();
        term = null;
        node.remove();
      },
    };
  }

  // A pane that waits for a choice of what it shows.
  function makeEmpty(id) {
    const node = el('section', 'one'), drawHead = makeHead(node, id), box = el('div', 'choose'), key = id.slice(0, 8);
    let from = null;
    const shell = button('btn main', '', `pane-new-shell-${key}`, () => go.here(from, id));
    const fresh = button('btn', 'New session…', `pane-new-session-${key}`, () => go.fresh(id));
    const other = el('details'), summary = el('summary', 'btn', 'A session that runs now…'), list = el('ul');
    summary.dataset.testId = `pane-running-${key}`;
    summary.append(icon('chev'));
    other.append(summary, list);
    box.append(el('p', '', 'What should this pane show?'), shell, fresh, other);
    node.append(box);
    node.close = () => close(node.pane);
    return {
      node,
      focus: () => (from ? shell : fresh).focus(),
      draw() {
        drawHead('', 'Empty pane', '', '', 'Remove this pane');
        from = about.of(Panes.beside(root, id)?.terminal) ?? source();
        shell.hidden = !from;
        if (from) put(shell, `Terminal in ${about.where(from)}`);
        const inside = new Set(Panes.leaves(root).map((p) => p.terminal));
        const others = about.sessions.filter((s) => s.terminal?.exited === null && !s.hidden && !inside.has(s.terminal.id));
        other.hidden = !others.length;
        Dash.sync(list, others, (s) => s.terminal.id, (s) => {
          const li = el('li'), b = button('btn', '', `pane-show-${s.terminal.id.slice(0, 8)}`, () => {
            Panes.change(Panes.make.put(id, s.terminal.id, about.where(s)));
            go.open((about.of(s.terminal.id) ?? s).id);
            focus();
          });
          b.append(el('span', 'cut'), el('span', 'num cut'));
          li.append(b);
          return li;
        }, (li, s) => {
          put(li.firstChild.firstChild, about.title(s));
          put(li.firstChild.lastChild, [RunsDraw.toolName(s), about.where(s), Panes.tabOf(s.terminal.id) && `tab ${Panes.tabOf(s.terminal.id).name}`].filter(Boolean).join(' · '));
        });
      },
      leave() { node.remove(); },
    };
  }

  /* ---------- The panes ---------- */
  let about = null; // sessions, title(), where(), of(terminal) and current, from the page
  let session = null; // the one in use, also while an empty pane beside it is chosen. None in an empty tab.
  let root = null, tabId = null; // what is shown: the tree of a tab, or one pane
  let at = null, now = null; // the pane in use, and its terminal, if it has one
  let empty = null, zoomed = null, drag = null; // ids of panes, and { key, ratio } of the line that is dragged
  const shown = new Map(); // by terminal, or by pane if it is empty
  const keyOf = (p) => p.terminal ?? p.id;
  const draw = () => { if (session || Panes.tab(tabId)) show(session, about, Panes.tab(tabId)); };

  function focus() {
    // Not on a phone, where it opens the keyboard.
    if (matchMedia('(pointer: coarse)').matches || !at) return;
    shown.get(keyOf(at))?.focus();
  }

  function select(p, zoom = null) {
    if (p.id === at.id) return;
    const s = p.terminal && about.of(p.terminal);
    if (p.terminal && !s) return;
    zoomed = zoom;
    empty = s ? null : p.id;
    if (s) go.focus(s.id); else draw();
  }

  function split(p, dir) {
    const { w, h } = Panes.places(root).panes.find((x) => x.pane.id === p.id);
    if (dir === 'row' ? w * area.clientWidth < 320 : h * area.clientHeight < 240) return go.say('This pane is too small to split.');
    if (!p.id) { adopt(); p = at; }
    if (!p.id) return;
    const fresh = crypto.randomUUID();
    empty = fresh;
    Panes.change(Panes.make.split(p.id, dir, fresh));
    focus();
  }

  // Takes a pane out of the layout, and the tab with its last one. What runs in it goes on.
  function close(p) {
    const s = p.terminal && about.of(p.terminal), heir = Panes.beside(root, p.id), rest = Panes.leaves(root).filter((x) => x.id !== p.id);
    // First, so that the others are not taken down with the tab of this one.
    if (p.id === at.id || (session && p.terminal === session.terminal.id)) {
      if (heir) select(heir); else if (p.terminal || !rest.length) leaveTab();
    }
    if (p.id) Panes.change(Panes.make.remove(p.id));
    if (!pane.hidden) focus();
    if (s?.terminal.exited === null && s.terminal.tool !== 'shell') go.say(`“${about.title(s)}” goes on. Find it under Active now.`);
  }

  function makeLine() {
    const node = el('div');
    node.tabIndex = 0;
    node.dataset.testId = 'pane-resize';
    set(node, { role: 'separator', 'aria-label': 'Resize panes', 'aria-valuemin': 15, 'aria-valuemax': 85 });
    const fair = (ratio) => Math.round(Math.min(0.85, Math.max(0.15, ratio)) * 1e4) / 1e4;
    // The focus stays in the terminal.
    node.onmousedown = (e) => e.preventDefault();
    node.onpointerdown = (e) => { if (!e.button) node.setPointerCapture(e.pointerId); };
    node.onpointermove = (e) => {
      if (!node.hasPointerCapture(e.pointerId)) return;
      const r = area.getBoundingClientRect(), { key, row, x, y, w, h } = node.line;
      drag = { key, ratio: fair(row ? ((e.clientX - r.left) / r.width - x) / w : ((e.clientY - r.top) / r.height - y) / h) };
      place();
    };
    node.onlostpointercapture = () => {
      if (!drag) return;
      const { key, ratio } = drag;
      drag = null;
      Panes.change(Panes.make.ratio(key, ratio));
    };
    node.onkeydown = (e) => {
      const by = !e.altKey && !e.ctrlKey && (node.line.row ? { ArrowLeft: -0.03, ArrowRight: 0.03 } : { ArrowUp: -0.03, ArrowDown: 0.03 })[e.key];
      if (!by) return;
      e.preventDefault();
      Panes.change(Panes.make.ratio(node.line.key, fair(node.line.ratio + by)));
    };
    return node;
  }

  function place() {
    const many = pane.classList.contains('many'), found = Panes.places(root, drag);
    for (const { pane: p, x, y, w, h } of found.panes) {
      const node = shown.get(keyOf(p))?.node;
      if (!node) continue;
      node.hidden = many && zoomed !== null && zoomed !== p.id;
      const [left, top, width, height] = !many ? ['', '', '', ''] : (zoomed ? [0, 0, 1, 1] : [x, y, w, h]).map((part, i) => `calc(${part * 100}% ${i < 2 ? '+ 3px' : '- 6px'})`);
      Object.assign(node.style, { left, top, width, height });
    }
    Dash.sync(lines, many && !zoomed ? found.lines : [], (l) => l.key, makeLine, (node, l) => {
      const { row, ratio, x, y, w, h } = node.line = l;
      node.className = `line ${row ? 'upright' : 'level'}`;
      set(node, { 'aria-orientation': row ? 'vertical' : 'horizontal', 'aria-valuenow': Math.round(ratio * 100) });
      Object.assign(node.style, row
        ? { left: `calc(${(x + w * ratio) * 100}% - 3px)`, top: `calc(${y * 100}% + 3px)`, height: `calc(${h * 100}% - 6px)` }
        : { top: `calc(${(y + h * ratio) * 100}% - 3px)`, left: `calc(${x * 100}% + 3px)`, width: `calc(${w * 100}% - 6px)` });
    });
  }

  // s: the session, or null and the tab, if that has none. a: see `about`.
  function show(s, a, tab) {
    about = a;
    if (s) tab = Panes.tabOf(s.terminal.id);
    if (s?.terminal.id !== session?.terminal.id || (tab?.id ?? null) !== tabId) empty = null;
    session = s;
    if (s) recent = s.terminal.id;
    tabId = tab?.id ?? null;
    root = tab?.root ?? { id: '', terminal: s.terminal.id };
    const all = Panes.leaves(root), many = all.length > 1 && !phone.matches;
    at = all.find((p) => !p.terminal && p.id === empty) ?? (s ? all.find((p) => p.terminal === s.terminal.id) : all.find((p) => !p.terminal) ?? all[0]);
    if (at.terminal) empty = null;
    if (tabId) last.set(tabId, at.id);
    if (zoomed !== at.id || !many) zoomed = null;
    pane.hidden = false;
    document.body.classList.add('split');
    if (many !== pane.classList.contains('many')) {
      pane.classList.toggle('many', many);
      if (many) bar.append(showDetails, shut); else { here.before(showDetails); head.append(shut); }
    }

    // A pane keeps its place in the page, as a move would take its focus and scroll position.
    const panes = phone.matches ? [at] : all, wanted = new Set(panes.map(keyOf)), typing = area.contains(document.activeElement);
    for (const [key, one] of shown) if (!wanted.has(key)) { shown.delete(key); one.leave(); }
    panes.forEach((p, i) => {
      const key = keyOf(p);
      if (!shown.has(key)) shown.set(key, p.terminal ? makeTerm(key) : makeEmpty(key));
      const { node } = shown.get(key);
      node.pane = p;
      node.classList.toggle('now', p === at);
      if (area.children[i] !== node) area.insertBefore(node, area.children[i]);
    });
    place();

    const next = at.terminal ? shown.get(at.terminal) : null;
    if (next !== now) {
      if (now) now.draft = reply.value;
      now = next;
      reply.value = now?.draft ?? '';
      clearTimeout(hintTimer);
      hint = '';
      const made = RunsDraw.makeClose('session-close', s?.terminal.tool === 'shell');
      shut.replaceWith(made);
      shut = made;
    }
    put(title, s ? about.title(s) : 'Empty pane');
    line.hidden = here.hidden = !s;
    if (s) {
      put(tag, RunsDraw.toolName(s));
      sid.update(s);
      here.update(s);
      shut.update(s);
    }
    details.hidden = !s || s.terminal.only;
    showDetails.hidden = details.hidden || !now;
    const [text, name] = STOP[s?.terminal.tool] ?? [];
    stop.hidden = !text;
    if (text) { put(stop, text); set(stop, { 'aria-label': name }); }
    if (!s || !now) shut.hidden = true;
    form.hidden = keys.hidden = !now;
    composer.hidden = !now && !many;
    put(to.lastChild, now && s ? `${about.title(s)} (${about.where(s)})` : 'no terminal');
    drawState();
    // Its terminal gave its place to another one.
    if (typing && !area.contains(document.activeElement)) focus();
  }

  function drawState() {
    if (pane.hidden) return;
    for (const one of shown.values()) one.draw();
    drawTabs();
    const code = now?.ended ?? session?.terminal.exited ?? null, off = !session || !now?.open();
    if (session) put(where, [about.where(session), RunsDraw.openedOf(session), code !== null && 'ended'].filter(Boolean).join(' · '));
    put(note, !now ? '' : code !== null ? `This session has ended${code ? ` (code ${code})` : ''}. It stays here for 10 minutes.` : now.live ? hint : now.problem);
    note.hidden = !note.textContent;
    for (const b of [submit, ...keys.children]) b.disabled = off;
    // Not while the connection is only being made again: that would close a phone keyboard.
    reply.disabled = code !== null;
  }

  function send() {
    if (!now?.open()) return;
    const text = reply.value.replace(/\x1b/g, '');
    reply.value = '';
    if (!text) return now.type('\r');
    now.send(text);
  }
  form.onsubmit = (e) => { e.preventDefault(); send(); };
  reply.onkeydown = (e) => {
    // The box has no use for it, and it is the key that stops claude and opencode.
    if (e.key === 'Escape' && !e.isComposing) { e.preventDefault(); return now?.type('\x1b'); }
    if (e.key !== 'Enter' || e.shiftKey || e.isComposing || matchMedia('(pointer: coarse)').matches) return;
    e.preventDefault();
    send();
  };

  // A click or the focus in a pane chooses it. The buttons of a pane act on it without that.
  for (const type of ['pointerdown', 'focusin']) area.addEventListener(type, (e) => {
    const node = e.target.closest('.one');
    if (node && !e.target.closest('.pane-acts, .shut')) select(node.pane);
  }, true);
  // The shortcuts of Windows Terminal, before the terminal gets the key. They go by the number of the key, as there:
  // with Shift, the + and - keys give other characters. Firefox has numbers of its own. AltGr types characters.
  const PLUS = [187, 107, 61, 171], MINUS = [189, 109, 173];
  pane.addEventListener('keydown', (e) => {
    if (!e.altKey || e.ctrlKey || e.metaKey || e.getModifierState('AltGraph') || phone.matches) return;
    if (e.shiftKey) {
      const dir = PLUS.includes(e.keyCode) ? 'row' : MINUS.includes(e.keyCode) ? 'column' : '';
      if (!dir) return;
      if (!e.repeat) split(at, dir);
    } else {
      if (!/^Arrow/.test(e.key) || root.id !== undefined) return;
      const p = Panes.next(root, at.id, e.key);
      if (p) { select(p); focus(); }
      // At the edge the key is for the program. Elsewhere it would leave the page.
      else if (e.target.closest('.xterm, textarea')) return;
    }
    e.preventDefault();
    e.stopPropagation();
  }, true);
  // Closes the pane in use, like its own button. It never gets here in a browser tab: there the browser closes its window.
  document.addEventListener('keydown', (e) => {
    if (e.keyCode !== 87 || !e.ctrlKey || !e.shiftKey || e.altKey || e.metaKey) return;
    e.preventDefault();
    e.stopPropagation();
    if (!e.repeat && !pane.hidden && !$('dialog[open]')) shown.get(keyOf(at))?.node.close(true);
  }, true);
  // The page has keys of its own.
  pane.addEventListener('keydown', (e) => e.stopPropagation());
  phone.addEventListener('change', () => { if (!pane.hidden) draw(); });

  return {
    pane, strip, show, adopt,
    setup(handlers) { go = handlers; },
    hide(a) {
      about = a;
      if (pane.hidden) return drawTabs();
      for (const one of shown.values()) one.leave();
      shown.clear();
      clearTimeout(hintTimer);
      hint = reply.value = '';
      session = root = tabId = at = now = empty = zoomed = null;
      pane.hidden = true;
      document.body.classList.remove('split');
      drawTabs();
    },
    // For a session that was chosen outside the panes.
    focus() {
      if (empty && session) { empty = null; draw(); }
      adopt();
      focus();
    },
    // Another terminal of the split that is shown, for when the one in use is gone.
    other: () => Panes.leaves(Panes.tab(tabId)?.root ?? {}).find((p) => p.terminal && p.terminal !== session?.terminal.id)?.terminal ?? null,
    // The pane of a shell that was closed.
    drop(terminal) {
      const tab = Panes.tabOf(terminal), p = tab && Panes.leaves(tab.root).find((x) => x.terminal === terminal);
      if (p && tab.id !== tabId) Panes.change(Panes.make.remove(p.id));
      else if (p || session?.terminal.id === terminal) close(p ?? at);
    },
  };
})();
