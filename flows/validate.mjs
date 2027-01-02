// The rules of a flow file. The runner uses them before it starts anything, and the Workflows page
// of the dashboard loads this same file, so it must work in a browser too: no imports.
export const TOOL_NAMES = ['claude', 'codex', 'opencode'];
const STEP_KEYS = ['id', 'tool', 'prompt', 'model', 'skill', 'write', 'verdict'];
export const REF = /\{([A-Za-z_][\w-]*)(?:\.([A-Za-z_]\w*))?\}/g;
export const COND = /^(!?)([A-Za-z_][\w-]*)\.pass$/;
/** The name of a saved flow: it is also a file name. */
export const NAME = /^(?!(?:con|prn|aux|nul|com\d|lpt\d)$)[a-z0-9][\w-]{0,59}$/i;

/**
 * Every problem of a flow, in the order of its steps: { message, at, field }. `at` is the step or block
 * object, null for the flow itself. `field` is id, tool, prompt, model, skill, write, verdict, max, cond,
 * steps or null.
 * scopes: for each step or block, a Map of the ids it can refer to -> whether that step gives a verdict.
 */
export function check(flow) {
  const ids = new Set(), errors = [], scopes = new Map();
  const fail = (at, field, message) => { errors.push({ message, at, field }); return false; };
  const only = (at, obj, keys, where) => {
    if (!obj || typeof obj !== 'object' || Array.isArray(obj)) return fail(at, null, `${where} must be an object`);
    for (const k of Object.keys(obj)) if (!keys.includes(k)) fail(at, null, `${where}: unknown field "${k}"`);
    return true;
  };

  // scope: Map id -> is it a verdict step. Only outputs guaranteed to exist are visible.
  function agent(s, scope) {
    if (!only(s, s, STEP_KEYS, `step "${s?.id}"`)) return;
    scopes.set(s, new Map(scope));
    if (typeof s.id !== 'string' || !/^[A-Za-z_][\w-]*$/.test(s.id) || s.id === 'input') {
      fail(s, 'id', `bad step id ${JSON.stringify(s.id)}: start with a letter or _, then letters, digits, _ or -, and not "input"`);
    } else if (ids.has(s.id)) fail(s, 'id', `duplicate id "${s.id}"`);
    ids.add(s.id);
    if (!TOOL_NAMES.includes(s.tool)) fail(s, 'tool', `step "${s.id}": tool must be claude, codex or opencode`);
    if (typeof s.prompt !== 'string' || !s.prompt) fail(s, 'prompt', `step "${s.id}": prompt required`);
    for (const k of ['write', 'verdict']) if (k in s && typeof s[k] !== 'boolean') fail(s, k, `step "${s.id}": ${k} must be true or false`);
    for (const k of ['model', 'skill']) {
      if (k in s && !/^[A-Za-z0-9][\w.:/#-]*$/.test(s[k])) fail(s, k, `step "${s.id}": bad ${k}`);
    }
    for (const [ref, id, field] of String(s.prompt ?? '').matchAll(REF)) {
      const known = id === 'input' ? !field
        : scope.has(id) && (!field || (scope.get(id) && ['pass', 'issues'].includes(field)));
      if (!known) fail(s, 'prompt', `step "${s.id}": unknown reference ${ref}`);
    }
  }

  function cond(at, text, scope) {
    scopes.set(at, new Map(scope));
    const m = typeof text === 'string' && text.match(COND);
    if (!m) fail(at, 'cond', `condition must be "id.pass" or "!id.pass", got ${JSON.stringify(text)}`);
    else if (!scope.get(m[2])) fail(at, 'cond', `condition "${text}": "${m[2]}" is not an earlier verdict step`);
  }

  function list(at, steps, scope) {
    if (!Array.isArray(steps) || !steps.length) return fail(at, 'steps', 'steps must be a non-empty list');
    for (const s of steps) {
      if (s?.parallel) {
        only(s, s, ['parallel'], 'parallel block');
        scopes.set(s, new Map(scope));
        if (!Array.isArray(s.parallel) || !s.parallel.length) { fail(s, 'steps', 'parallel must be a non-empty list'); continue; }
        for (const child of s.parallel) agent(child, scope);
        if (s.parallel.filter((c) => c?.write).length > 1) fail(s, 'steps', 'parallel block has more than one write:true step');
        for (const child of s.parallel) scope.set(child?.id, !!child?.verdict);
      } else if (s?.loop) {
        only(s, s, ['loop'], 'loop block');
        if (!only(s, s.loop, ['max', 'until', 'steps'], 'loop')) continue;
        if (!Number.isInteger(s.loop.max) || s.loop.max < 1) fail(s, 'max', 'loop needs max (whole number, 1 or more)');
        list(s, s.loop.steps, scope); // body runs at least once, so its ids stay visible
        cond(s, s.loop.until, scope);
      } else if (s && typeof s === 'object' && 'if' in s) {
        only(s, s, ['if', 'then'], 'if block');
        cond(s, s.if, scope);
        list(s, s.then, new Map(scope)); // may not run: its ids stay inside
      } else {
        agent(s, scope);
        scope.set(s?.id, !!s?.verdict);
      }
    }
  }

  if (only(null, flow, ['steps'], 'flow')) list(null, flow.steps, new Map());
  return { errors, scopes };
}

/** Throws the first problem. */
export function validate(flow) {
  const [first] = check(flow).errors;
  if (first) throw new Error(`Invalid flow: ${first.message}`);
}
