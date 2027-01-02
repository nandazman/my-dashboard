import test from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { createCall, exec, findFlow, parsers, parseVerdict, record, runFlow, runsFolder, savedFolder, validate, TOOLS } from './run.mjs';
import { check, NAME, TOOL_NAMES } from './validate.mjs';

const lines = (...events) => events.map((e) => JSON.stringify(e)).join('\n');

// Captured from claude 2.1.358, opencode 2.6.7 and codex-cli 0.160.0, trimmed to the fields that matter.
const CLAUDE = lines(
  { type: 'system', subtype: 'init', tools: ['Glob', 'Grep', 'Read'] },
  { type: 'result', subtype: 'success', is_error: false, result: 'Blue', usage: { input_tokens: 2, cache_creation_input_tokens: 7200, cache_read_input_tokens: 3310, output_tokens: 5 } },
);
const OPENCODE = lines(
  { type: 'step_start', part: { type: 'step-start' } },
  { type: 'tool_use', part: { type: 'tool', tool: 'read', state: { status: 'completed', output: '1: hello123' } } },
  { type: 'step_finish', part: { type: 'step-finish', reason: 'tool-calls', tokens: { input: 6, output: 27, reasoning: 23, cache: { read: 0, write: 31065 } } } },
  { type: 'step_start', part: { type: 'step-start' } },
  { type: 'text', part: { type: 'text', text: 'hello123' } },
  { type: 'step_finish', part: { type: 'step-finish', reason: 'stop', tokens: { input: 6, output: 7, reasoning: 9, cache: { read: 31065, write: 83 } } } },
);
const OPENCODE_ERROR = lines({ type: 'error', error: { type: 'provider.no-route', message: 'Model unavailable: alibaba/nope-model' } });
const CODEX_ERROR = lines(
  { type: 'thread.started', thread_id: 'x' },
  { type: 'turn.started' },
  { type: 'error', message: 'Reconnecting... 5/5 (workspace routing discovery unauthorized (401))' },
  { type: 'turn.failed', error: { message: 'workspace routing discovery unauthorized (401)' } },
);
// NOT captured (codex login was expired): built from the event and field names in the codex 0.160.0 binary.
const CODEX_OK = lines(
  { type: 'turn.started' },
  { type: 'item.completed', item: { type: 'agent_message', text: 'ok' } },
  { type: 'turn.completed', usage: { input_tokens: 100, cached_input_tokens: 40, output_tokens: 7 } },
);

test('parsers', () => {
  assert.deepEqual(parsers.claude(CLAUDE), { output: 'Blue', tokens: { input: 10512, output: 5 }, error: null });
  assert.deepEqual(parsers.opencode(OPENCODE), { output: 'hello123', tokens: { input: 62225, output: 66 }, error: null });
  assert.deepEqual(parsers.codex(CODEX_OK), { output: 'ok', tokens: { input: 100, output: 7 }, error: null });
  assert.match(parsers.opencode(OPENCODE_ERROR).error, /Model unavailable/);
  assert.match(parsers.codex(CODEX_ERROR).error, /401/);
  for (const parse of Object.values(parsers)) assert.ok(parse('').error, 'no output is never a success');
});

test('verdict: only a final, well-typed JSON object counts', () => {
  assert.deepEqual(parseVerdict('Looks fine.\n{"pass": true, "issues": ""}'), { pass: true, issues: '' });
  assert.deepEqual(parseVerdict('```json\n{"pass":false,"issues":"use {x}"}\n```'), { pass: false, issues: 'use {x}' });
  for (const bad of ['pass', '{"pass":"true","issues":""}', '{"pass":true}', '{"pass":true,"issues":""} but actually no', '']) {
    assert.throws(() => parseVerdict(bad), bad);
  }
});

const step = (id, extra) => ({ id, tool: 'claude', prompt: 'p', ...extra });

test('validation', () => {
  validate(JSON.parse(readFileSync(new URL('./feature.json', import.meta.url))));
  const review = step('r', { verdict: true });
  const bad = {
    'unknown field': [step('a', { wrtie: true })],
    'bad tool': [step('a', { tool: 'constructor' })],
    duplicate: [step('a'), step('a')],
    'later reference': [step('a', { prompt: '{b}' }), step('b')],
    'sibling reference': [{ parallel: [step('a'), step('b', { prompt: '{a}' })] }],
    'field on non-verdict': [step('a'), step('b', { prompt: '{a.issues}' })],
    'reference out of if': [review, { if: 'r.pass', then: [step('a')] }, step('b', { prompt: '{a}' })],
    'two writers': [{ parallel: [step('a', { write: true }), step('b', { write: true })] }],
    'no max': [{ loop: { until: 'r.pass', steps: [review] } }],
    'code condition': [review, { if: 'r.pass || true', then: [step('a')] }],
    'condition without verdict': [step('a'), { if: 'a.pass', then: [step('b')] }],
    'nested in parallel': [{ parallel: [{ loop: { max: 1 } }] }],
  };
  for (const [name, steps] of Object.entries(bad)) assert.throws(() => validate({ steps }), /Invalid flow/, name);
});

test('check finds every problem, with its step and field', () => {
  assert.deepEqual(Object.keys(TOOLS), TOOL_NAMES);
  const fix = step('fix', { prompt: '{reveiw.issues} {plan}', model: '-x' });
  const loop = { loop: { max: 0, until: '', steps: [step('review', { verdict: true }), { if: '!review.pass', then: [fix] }] } };
  const empty = { parallel: [] };
  const { errors, scopes } = check({ steps: [step('plan', { prompt: '' }), loop, empty] });
  assert.deepEqual(errors.map((e) => [e.at?.id ?? Object.keys(e.at)[0], e.field]),
    [['plan', 'prompt'], ['loop', 'max'], ['fix', 'model'], ['fix', 'prompt'], ['loop', 'cond'], ['parallel', 'steps']]);
  assert.match(errors[3].message, /unknown reference \{reveiw.issues\}/);
  assert.deepEqual([...scopes.get(fix)], [['plan', false], ['review', true]]);
  assert.deepEqual([...scopes.get(empty)], [['plan', false], ['review', true]]);
  // A file can hold anything: a problem, never a crash.
  for (const odd of [null, [], 'x', {}, { steps: [null, 1, [], { parallel: 1 }, { parallel: [null] }, { loop: 1 }, { loop: {} }, { if: null }, { id: 1, prompt: 1 }] }]) {
    assert.ok(check(odd).errors.length, JSON.stringify(odd));
  }
});

test('a saved flow is found by name, a file by path', (t) => {
  const home = mkdtempSync(join(tmpdir(), 'flow-'));
  t.after(() => rmSync(home, { recursive: true, force: true }));
  const env = { ...process.env, LOCALAPPDATA: home, HOME: home };
  const folder = savedFolder(env, process.platform, home);
  mkdirSync(folder, { recursive: true });
  const file = join(folder, 'mine.json');
  writeFileSync(file, JSON.stringify({ steps: [step('a')] }));
  writeFileSync(join(folder, 'bad.json'), JSON.stringify({ steps: [step('a', { prompt: '{b}' })] }));
  assert.deepEqual(findFlow('mine', folder), { path: file, name: 'mine' });
  assert.deepEqual(findFlow('other', folder), { path: resolve('other'), name: null });
  assert.deepEqual(findFlow('../workflows/mine', folder).name, null);
  for (const bad of ['', '..', 'a/b', 'a\\b', 'a.json', '-x', 'NUL', 'com1', 'x'.repeat(61), 'a\n']) assert.ok(!NAME.test(bad), bad);
  const run = (...args) => spawnSync(process.execPath, [fileURLToPath(new URL('./run.mjs', import.meta.url)), ...args], { env, encoding: 'utf8', windowsHide: true });
  assert.deepEqual([run('--check', 'mine').stdout, run('--check', file).status], ['Valid.\n', 0]);
  const bad = run('--check', 'bad');
  assert.deepEqual([bad.status, bad.stderr], [1, 'Invalid flow: step "a": unknown reference {b}\n']);
});

// Fake agent: verdict steps take the next value from `passes`.
function fake(passes) {
  const calls = [];
  const call = async (s, prompt) => {
    calls.push([s.id, prompt]);
    return s.verdict ? { output: 'v', verdict: { pass: passes.shift(), issues: 'broken' } } : { output: `out-${s.id}` };
  };
  return { calls, call };
}
const LOOP = {
  steps: [
    step('plan', { prompt: '{input}' }),
    { loop: { max: 2, until: 'r.pass', steps: [
      step('r', { verdict: true, prompt: 'review {plan}' }),
      { if: '!r.pass', then: [step('fix', { prompt: 'Fix: {r.issues}' })] },
    ] } },
  ],
};

test('condition and loop: fixes until pass', async () => {
  const { calls, call } = fake([false, true]);
  await runFlow(LOOP, { input: 'do {it}', call });
  assert.deepEqual(calls.map((c) => c[0]), ['plan', 'r', 'fix', 'r']);
  assert.equal(calls[0][1], 'do {it}', 'task text is not expanded again');
  assert.match(calls[1][1], /^review out-plan\n\nEnd your reply/);
  assert.equal(calls[2][1], 'Fix: broken');
});

test('loop exhausted is an error', async () => {
  await assert.rejects(runFlow(LOOP, { input: 't', call: fake([false, false]).call }), /2 rounds.*Your call/);
});

test('invalid flow runs nothing', async () => {
  const { calls, call } = fake([]);
  await assert.rejects(runFlow({ steps: [step('a'), step('b', { prompt: '{nope}' })] }, { input: 't', call }), /unknown reference/);
  assert.equal(calls.length, 0);
});

test('parallel waits for all, then fails', async () => {
  let slowDone = false;
  const call = async (s) => {
    if (s.id === 'a') throw new Error('boom');
    await new Promise((r) => setTimeout(r, 20));
    slowDone = true;
    return { output: '' };
  };
  await assert.rejects(runFlow({ steps: [{ parallel: [step('a'), step('b')] }] }, { input: 't', call }), /boom/);
  assert.ok(slowDone);
});

test('permissions: read-only unless write:true, never skip-all', () => {
  for (const tool of Object.keys(TOOLS)) {
    for (const write of [false, true]) {
      const all = JSON.stringify(TOOLS[tool]({ tool, write }));
      assert.doesNotMatch(all, /dangerously|bypass|--auto|full-access/);
      assert.equal(/acceptEdits|workspace-write|\\"edit\\"/.test(all), write, `${tool} write=${write}`);
    }
  }
});

test('session ID is saved as soon as it appears, while the call still runs', async (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'flow-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const events = {
    claude: { type: 'system', subtype: 'init', session_id: 'c-1' },
    codex: { type: 'thread.started', thread_id: 'x-1' },
    opencode: { type: 'step_start', sessionID: 'o-1' },
  };
  for (const [tool, event] of Object.entries(events)) {
    const rows = [], saved = [];
    const save = () => saved.push(rows.map((r) => [r.status, r.sessionId]));
    const line = `${JSON.stringify(event)}\n`;
    const run = async (spec, prompt, cwd, onStdout) => {
      onStdout(line.slice(0, 10)); // a line split across chunks
      assert.equal(rows[0].sessionId, null);
      onStdout(line.slice(10));
      assert.deepEqual(saved.at(-1), [['running', Object.values(event).at(-1)]]);
      return { stdout: line, stderr: '', code: 1 };
    };
    await assert.rejects(createCall({ cwd: dir, dir, rows, save, log: () => {}, run })(step('a', { tool }), 'p'));
    assert.deepEqual(saved.map((s) => s[0][0]), ['running', 'running', 'failed']);
  }
});

test('run folder records each call; a bad verdict fails the step', async (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'flow-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const rows = [];
  const call = createCall({ cwd: dir, dir, rows, log: () => {}, run: async () => ({ stdout: CLAUDE, stderr: '', code: 0 }) });
  await call(step('a'), 'hello');
  await assert.rejects(call(step('b', { verdict: true }), 'judge'), /did not end with/);
  assert.equal(readFileSync(join(dir, 'calls/01-a.prompt.txt'), 'utf8'), 'hello');
  assert.equal(readFileSync(join(dir, 'calls/01-a.output.txt'), 'utf8'), 'Blue');
  assert.deepEqual(rows.map((r) => [r.status, r.input, r.output]), [['ok', 10512, 5], ['failed', 10512, 5]]);
});

test('runs go to the folder of the dashboard, from any working directory', () => {
  assert.equal(runsFolder({ LOCALAPPDATA: 'L' }, 'win32', 'H'), join('L', 'agent-dashboard', 'flows'));
  assert.equal(runsFolder({}, 'win32', 'H'), join('H', 'AppData', 'Local', 'agent-dashboard', 'flows'));
  assert.equal(runsFolder({}, 'linux', 'H'), join('H', '.local', 'state', 'agent-dashboard', 'flows'));
});

test('a run is marked finished also when it fails, and beats while it goes', async (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'flow-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const path = join(dir, 'summary.json'), read = () => JSON.parse(readFileSync(path, 'utf8'));
  const summary = { error: null };
  await record(summary, path, async () => {
    assert.equal(read().finished, null);
    rmSync(path);
    await new Promise((r) => setTimeout(r, 50));
    assert.equal(read().finished, null, 'written again by the beat');
    throw new Error('boom');
  }, 10);
  assert.equal(read().error, 'boom');
  assert.equal(typeof read().finished, 'number');
});

test('a stop file ends the agents and what they started, and no later step starts', { timeout: 30_000 }, async (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'flow-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const path = join(dir, 'summary.json'), pids = [], rows = [], summary = { error: null, calls: rows };
  const until = async (ok) => { while (!ok()) await new Promise((r) => setTimeout(r, 20)); };
  const alive = (pid) => { try { process.kill(pid, 0); return true; } catch { return false; } };
  // Each agent starts a program of its own, which also holds its output open.
  const kid = 'setInterval(() => {}, 1000)';
  const agent = `const k = require('child_process').spawn(process.execPath, ['-e', '${kid}'], { stdio: 'inherit', windowsHide: true }); console.log(JSON.stringify({ pids: [process.pid, k.pid] })); ${kid}`;
  const run = (spec, prompt, cwd, onStdout, stop) => {
    if (prompt === 'quick') return { stdout: CLAUDE, stderr: '', code: 0 };
    return exec({ cmd: process.execPath, args: ['-e', agent] }, prompt, cwd, (d) => { pids.push(...JSON.parse(d).pids); onStdout(d); }, stop);
  };
  const flow = { steps: [step('a', { prompt: 'quick' }), { parallel: [step('b'), step('c')] }, step('d')] };
  const going = record(summary, path, (save, stop) => runFlow(flow, { input: 't', call: createCall({ cwd: dir, dir, rows, save, stop, log: () => {}, run }) }));
  await until(() => pids.length === 4);
  assert.ok(pids.every(alive));
  writeFileSync(join(dir, 'stop'), '');
  await going;
  await until(() => !pids.some(alive));
  const saved = JSON.parse(readFileSync(path, 'utf8'));
  assert.deepEqual(saved.calls.map((c) => [c.call, c.status]), [['01-a', 'ok'], ['02-b', 'stopped'], ['03-c', 'stopped']]);
  assert.deepEqual([saved.stopped, typeof saved.finished], [true, 'number']);
  assert.match(saved.error, /^Stopped/);
  assert.ok(!existsSync(join(dir, 'calls', '04-d.prompt.txt')));
});

test('a stop between two steps starts nothing', async (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'flow-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const rows = [], run = () => assert.fail('started');
  await assert.rejects(createCall({ cwd: dir, dir, rows, run, stop: AbortSignal.abort() })(step('a'), 'p'), /^Error: Stopped/);
  assert.equal(rows.length, 0);
});
