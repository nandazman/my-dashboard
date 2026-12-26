// Small Markdown view for briefs and reports: window.renderMd(target, text).
// The text is untrusted log content. Nodes are built with createElement and textContent only,
// links are http/https only, and nothing is ever loaded from it (images stay text).
// target.localUrls then holds the localhost addresses that are not links, for the page to offer.
(() => {
  // Past these limits text is shown as it is, so huge or odd input cannot freeze the page.
  const MAX_CHARS = 200000;
  const MAX_DEPTH = 8;
  const MAX_COLUMNS = 100;

  const CSS = `
.md { --md-line: var(--line, light-dark(#e2e5e9, #2a2f35)); --md-code: light-dark(#0000000d, #ffffff14); font: 14px/1.6 system-ui, sans-serif; overflow-wrap: anywhere; }
.md > :first-child { margin-top: 0; }
.md > :last-child { margin-bottom: 0; }
.md p { margin: 8px 0; white-space: pre-wrap; }
.md h4, .md h5, .md h6 { margin: 16px 0 6px; line-height: 1.3; font-size: 14px; }
.md h4.md-h1 { font-size: 18px; }
.md h5.md-h2 { font-size: 16px; }
.md ul, .md ol { margin: 8px 0; padding-left: 24px; }
.md li { margin: 2px 0; }
.md li > p, .md li > ul, .md li > ol { margin: 0; }
.md code { font: 12.5px/1.6 ui-monospace, Consolas, monospace; background: var(--md-code); border-radius: 4px; padding: 1px 4px; }
.md pre { margin: 8px 0; padding: 8px 12px; max-width: 100%; overflow: auto; white-space: pre; border: 1px solid var(--md-line); border-radius: 8px; background: var(--md-code); }
.md pre code { background: none; padding: 0; overflow-wrap: normal; }
.md-table { margin: 8px 0; max-width: 100%; overflow-x: auto; }
.md table { border-collapse: collapse; }
.md th, .md td { border: 1px solid var(--md-line); padding: 4px 10px; text-align: left; vertical-align: top; overflow-wrap: normal; min-width: 6ch; max-width: 60ch; }
.md th { background: var(--md-code); }
.md blockquote { margin: 8px 0; padding: 0 12px; border-left: 3px solid var(--md-line); opacity: 0.85; }
.md hr { border: 0; border-top: 1px solid var(--md-line); margin: 16px 0; }
.md pre:focus-visible, .md-table:focus-visible { outline: 2px solid var(--accent, currentColor); outline-offset: -2px; }`;

  const make = (tag, text) => {
    const node = document.createElement(tag);
    if (text !== undefined) node.textContent = text;
    return node;
  };
  const add = (parent, tag, text) => parent.appendChild(make(tag, text));
  const addText = (parent, text) => { if (text) parent.appendChild(document.createTextNode(text)); };

  const space = (c) => c === undefined || /\s/.test(c);
  const word = (c) => c !== undefined && /[\p{L}\p{N}]/u.test(c);

  // Returns the first position at or after `from` that `search` accepts. Callers only move
  // forward, so remembering the last answer keeps the whole scan linear.
  function forward(search) {
    let found = -1;
    return (from) => {
      if (found < from) {
        found = search(from);
        if (found < 0) found = Infinity;
      }
      return found;
    };
  }

  // Closing marker of bold or italic. "/" next to a star is a file glob, not emphasis.
  function closer(s, mark) {
    const c = mark[0];
    return forward((from) => {
      for (let j = s.indexOf(mark, from); j >= 0; j = s.indexOf(mark, j)) {
        if (mark.length === 2) while (s[j + 2] === c) j++;
        else if (s[j + 1] === c) { j += 2; continue; }
        if (!space(s[j - 1]) && s[j - 1] !== '/' && !word(s[j + mark.length])) return j;
        j += mark.length;
      }
      return -1;
    });
  }

  function inline(parent, s, depth = 0) {
    if (depth >= MAX_DEPTH) return addText(parent, s);
    const ticks = new Map(); // run length -> positions of backtick runs
    for (const m of s.matchAll(/`+/g)) {
      if (!ticks.has(m[0].length)) ticks.set(m[0].length, []);
      ticks.get(m[0].length).push(m.index);
    }
    const next = new Map();
    const find = (key, build) => {
      if (!next.has(key)) next.set(key, build());
      return next.get(key);
    };
    const char = (c) => find(c, () => forward((from) => s.indexOf(c, from)));

    let done = 0; // everything before this is already in the page
    let i = 0;
    const flush = () => addText(parent, s.slice(done, i));
    while (i < s.length) {
      const c = s[i];
      if (c === '\\' && '*`[]'.includes(s[i + 1] || ' ')) {
        flush();
        done = i + 1;
        i += 2;
        continue;
      }
      if (c === '`') {
        let n = 1;
        while (s[i + n] === '`') n++;
        const at = ticks.get(n) || [];
        const end = find(`tick${n}`, () => {
          let k = 0;
          return forward((from) => {
            while (k < at.length && at[k] < from) k++;
            return k < at.length ? at[k] : -1;
          });
        })(i + n);
        if (end !== Infinity) {
          flush();
          let code = s.slice(i + n, end);
          if (code.length > 2 && code[0] === ' ' && code.endsWith(' ')) code = code.slice(1, -1);
          add(parent, 'code', code);
          done = i = end + n;
        } else i += n;
        continue;
      }
      if (c === '*' || c === '_') {
        const n = s[i + 1] === c ? 2 : 1;
        const mark = c.repeat(n);
        if (!word(s[i - 1]) && !space(s[i + n]) && s[i + n] !== '/') {
          const end = find(mark, () => closer(s, mark))(i + n + 1);
          if (end !== Infinity) {
            flush();
            inline(add(parent, n === 2 ? 'strong' : 'em'), s.slice(i + n, end), depth + 1);
            done = i = end + n;
            continue;
          }
        }
        i += n;
        continue;
      }
      // An image is left as its own source text.
      if (c === '!' && s[i + 1] === '[') {
        i += 2;
        continue;
      }
      if (c === '[') {
        const mid = char(']')(i + 1);
        if (mid !== Infinity && s[mid + 1] === '(') {
          let end = char(')')(mid + 2);
          if (end !== Infinity && end - mid < 2050) {
            let url = s.slice(mid + 2, end);
            if (url.includes('(') && s[end + 1] === ')') url = s.slice(mid + 2, ++end);
            if (/^https?:\/\/[^\s\u0000-\u001f]+$/i.test(url)) {
              flush();
              const a = add(parent, 'a');
              a.setAttribute('href', url);
              a.setAttribute('rel', 'noopener noreferrer');
              a.setAttribute('target', '_blank');
              a.setAttribute('data-test-id', 'runs-md-link');
              inline(a, s.slice(i + 1, mid), depth + 1);
              done = i = end + 1;
              continue;
            }
          }
        }
      }
      i++;
    }
    i = s.length;
    flush();
  }

  // Only this computer, and only with nothing between the host and the port, path or end:
  // that refuses localhost.evil.com and localhost@evil.com.
  const LOCAL = /^https?:\/\/(?:localhost|127\.0\.0\.1)(?::\d{1,5})?(?:[/?#]|$)/i;
  const MAX_LOCAL = 8;
  // Addresses on this computer that are in the text but not already a link, such as one in a code span.
  function localUrls(node, found = new Set()) {
    if (node.tagName === 'A') return found;
    if (node.childNodes?.length) {
      for (const child of node.childNodes) localUrls(child, found);
      return found;
    }
    for (const [match] of node.textContent.matchAll(/\bhttps?:\/\/[^\s"'<>`|\\]+/gi)) {
      if (found.size >= MAX_LOCAL) break;
      const closing = match.includes('(') ? /[.,;:!?*\]}]/ : /[.,;:!?*)\]}]/; // f(x) keeps its bracket
      let end = match.length;
      while (closing.test(match[end - 1])) end--;
      const text = match.slice(0, end);
      if (LOCAL.test(text)) try { found.add(new URL(text).href); } catch { /* such as port 99999 */ }
    }
    return found;
  }

  const FENCE = /^( {0,3})(`{3,}|~{3,})([^`]*)$/;
  const HEADING = /^ {0,3}(#{1,6})(?:[ \t]+|$)/;
  const QUOTE = /^ {0,3}>/;
  const ITEM = /^([ \t]*)([-*+]|\d{1,9}[.)])([ \t]+|$)/;
  const blank = (line) => !line.trim();
  const indentOf = (line) => line.length - line.trimStart().length;
  const isRule = (line) => /^(?:-{3,}|\*{3,}|_{3,})$/.test(line.replace(/[ \t]/g, ''));

  function cells(line) {
    let row = line.trim();
    if (row.startsWith('|')) row = row.slice(1);
    if (row.endsWith('|') && !row.endsWith('\\|')) row = row.slice(0, -1);
    return row.split(/(?<!\\)\|/).map((cell) => cell.trim().replaceAll('\\|', '|'));
  }

  function isTable(lines, i) {
    if (!lines[i].includes('|') || !lines[i + 1]?.includes('-')) return false;
    const rule = cells(lines[i + 1]);
    return rule.length <= MAX_COLUMNS && rule.length === cells(lines[i]).length && rule.every((c) => /^:?-+:?$/.test(c));
  }

  const startsBlock = (lines, i) => FENCE.test(lines[i]) || HEADING.test(lines[i]) || QUOTE.test(lines[i])
    || ITEM.test(lines[i]) || isRule(lines[i]) || isTable(lines, i);

  function scrollable(node, label) {
    node.setAttribute('tabindex', '0');
    node.setAttribute('role', 'region');
    node.setAttribute('aria-label', label);
    return node;
  }

  // One list starting at lines[i]. Returns the first line after it.
  function list(parent, lines, i, depth) {
    const first = ITEM.exec(lines[i]);
    const base = first[1].length;
    const ordered = /\d/.test(first[2]);
    const root = add(parent, ordered ? 'ol' : 'ul');
    if (ordered && parseInt(first[2], 10) !== 1) root.setAttribute('start', String(parseInt(first[2], 10)));
    while (i < lines.length) {
      const m = ITEM.exec(lines[i]);
      if (!m || isRule(lines[i]) || m[1].length < base || m[1].length > base + 1 || /\d/.test(m[2]) !== ordered) break;
      const inner = m[1].length + m[2].length + 1; // where the item's text starts
      const body = [lines[i].slice(m[0].length)];
      i++;
      let fence = null;
      while (i < lines.length) {
        let j = i;
        while (j < lines.length && blank(lines[j])) j++;
        if (j === lines.length) break;
        const deeper = indentOf(lines[j]) > m[1].length + (ITEM.test(lines[j]) ? 1 : 0);
        // A line that is not indented still belongs to the item if it only wraps its text.
        if (!deeper && (j > i || fence || startsBlock(lines, j))) break;
        for (; i < j; i++) body.push('');
        const line = lines[i].slice(Math.min(inner, indentOf(lines[i])));
        const mark = FENCE.exec(line);
        if (mark) fence = fence ? null : mark[2];
        body.push(line);
        i++;
      }
      blocks(add(root, 'li'), body, depth + 1);
      let j = i;
      while (j < lines.length && blank(lines[j])) j++;
      // Blank lines between two items do not split the list.
      if (j < lines.length && ITEM.test(lines[j])) i = j;
    }
    return i;
  }

  function blocks(parent, lines, depth = 0) {
    if (depth >= MAX_DEPTH) return void add(parent, 'p', lines.join('\n'));
    let i = 0;
    while (i < lines.length) {
      const line = lines[i];
      let m;
      if (blank(line)) {
        i++;
      } else if ((m = FENCE.exec(line))) {
        const [, indent, mark] = m;
        const code = [];
        for (i++; i < lines.length; i++) {
          const end = lines[i].trim();
          if (end.startsWith(mark) && end === mark[0].repeat(end.length)) break;
          code.push(lines[i].slice(Math.min(indent.length, indentOf(lines[i]))));
        }
        i++;
        add(scrollable(add(parent, 'pre'), 'Code'), 'code', code.join('\n'));
      } else if ((m = HEADING.exec(line))) {
        const level = m[1].length;
        let text = line.slice(m[0].length).trimEnd();
        let end = text.length;
        while (text[end - 1] === '#') end--;
        if (end === 0 || text[end - 1] === ' ') text = text.slice(0, end).trimEnd();
        // h4 to h6 only: the page's own headings sit above these.
        const h = add(parent, `h${Math.min(6, level + 3)}`);
        h.className = `md-h${level}`;
        inline(h, text);
        i++;
      } else if (isRule(line)) {
        add(parent, 'hr');
        i++;
      } else if (QUOTE.test(line)) {
        const quoted = [];
        for (; i < lines.length && QUOTE.test(lines[i]); i++) quoted.push(lines[i].replace(/^ {0,3}> ?/, ''));
        blocks(add(parent, 'blockquote'), quoted, depth + 1);
      } else if (ITEM.test(line)) {
        i = list(parent, lines, i, depth);
      } else if (isTable(lines, i)) {
        const wrap = scrollable(add(parent, 'div'), 'Table');
        wrap.className = 'md-table';
        const table = add(wrap, 'table');
        const head = cells(line);
        const top = add(add(table, 'thead'), 'tr');
        for (const cell of head) inline(add(top, 'th'), cell);
        const body = add(table, 'tbody');
        for (i += 2; i < lines.length && !blank(lines[i]) && lines[i].includes('|'); i++) {
          const row = cells(lines[i]);
          // Extra cells stay visible in the last column.
          if (row.length > head.length) row.push(row.splice(head.length - 1).join(' | '));
          const tr = add(body, 'tr');
          for (const cell of row) inline(add(tr, 'td'), cell);
        }
      } else {
        const text = [line];
        for (i++; i < lines.length && !blank(lines[i]) && !startsBlock(lines, i); i++) text.push(lines[i]);
        inline(add(parent, 'p'), text.join('\n'));
      }
    }
  }

  let styled = false;
  function renderMd(target, markdownText) {
    const text = String(markdownText ?? '');
    // Same text already shown: leave it, so scroll and text selection survive the poll.
    if (target.mdRoot && target.mdRoot.parentNode === target && target.mdText === text) return;
    if (!styled && document.head) {
      add(document.head, 'style', CSS);
      styled = true;
    }
    const root = make('div');
    root.className = 'md';
    let shown = text.replace(/\r\n?/g, '\n');
    let rest = '';
    if (shown.length > MAX_CHARS) {
      rest = shown.slice(MAX_CHARS);
      shown = shown.slice(0, MAX_CHARS);
    }
    blocks(root, shown.split('\n'));
    if (rest) {
      add(root, 'p', 'Very long text: the rest is shown without formatting.');
      add(scrollable(add(root, 'pre'), 'Rest of the text'), 'code', rest);
    }
    target.replaceChildren(root);
    target.mdRoot = root;
    target.mdText = text;
    target.localUrls = [...localUrls(root)];
  }

  window.renderMd = renderMd;
})();
