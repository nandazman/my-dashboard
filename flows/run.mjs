// Run a flow file across the claude, codex and opencode CLIs, headless.
// Usage: node flows/run.mjs <flow> "<task>" [--cwd dir]
//        node flows/run.mjs --check <flow>
// <flow> is a file, or the name of a flow that is saved in the dashboard.
import { spawn, spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, realpathSync, renameSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { delimiter, dirname, join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { COND, NAME, REF, validate } from './validate.mjs';

export { validate };

const VERDICT_ASK = 'End your reply with exactly one JSON object as the very last thing: {"pass": true or false, "issues": "what is wrong, empty if nothing"}';
// A write step has nobody to ask; without this, "ask before editing" rules make it stop and wait.
const WRITE_NOTE = 'You run headless and nobody can answer questions. Editing files in the working directory is already approved for this step.';

const STOPPED = 'Stopped from the Workflows page. The files stay as the last step left them.';

// ---------- flow logic ----------

export function fill(prompt, input, results) {
  return prompt.replace(REF, (ref, id, field) => {
    const value = id === 'input' ? input : field ? results[id]?.verdict?.[field] : results[id]?.output;
    if (value === undefined) throw new Error(`Unknown reference ${ref}`);
    return String(value);
  });
}

export function test(condition, results) {
  const [, not, id] = condition.match(COND);
  const pass = results[id]?.verdict?.pass;
  if (typeof pass !== 'boolean') throw new Error(`No verdict for "${id}"`);
  return not ? !pass : pass;
}

export function parseVerdict(text) {
  const t = text.trim().replace(/\n?```$/, '').trim();
  for (let i = t.lastIndexOf('{'); i >= 0; i = i ? t.lastIndexOf('{', i - 1) : -1) {
    let v;
    try { v = JSON.parse(t.slice(i)); } catch { continue; }
    if (typeof v.pass === 'boolean' && typeof v.issues === 'string') return { pass: v.pass, issues: v.issues };
    break;
  }
  throw new Error('verdict step did not end with {"pass":bool,"issues":string}');
}

export function buildPrompt(step, input, results) {
  return [
    step.skill && `Use the "${step.skill}" skill: load it before you start and follow it.`,
    step.write && WRITE_NOTE,
    fill(step.prompt, input, results),
    step.verdict && VERDICT_ASK,
  ].filter(Boolean).join('\n\n');
}

/** call(step, prompt) -> Promise<output text>; throws when the agent fails. */
export async function runFlow(flow, { input, call }) {
  validate(flow);
  const results = {};
  async function agent(step) {
    const { output, verdict } = await call(step, buildPrompt(step, input, results));
    results[step.id] = { output, verdict };
  }
  async function list(steps) {
    for (const s of steps) {
      if (s.parallel) {
        const failed = (await Promise.allSettled(s.parallel.map(agent))).find((r) => r.status === 'rejected');
        if (failed) throw failed.reason;
      } else if (s.loop) {
        let done = false;
        for (let n = 0; n < s.loop.max && !done; n++) {
          await list(s.loop.steps);
          done = test(s.loop.until, results);
        }
        if (!done) throw new Error(`Loop stopped after ${s.loop.max} rounds, "${s.loop.until}" still false. Your call.`);
      } else if ('if' in s) {
        if (test(s.if, results)) await list(s.then);
      } else {
        await agent(s);
      }
    }
  }
  await list(flow.steps);
  return results;
}

// ---------- CLI adapters ----------

const jsonLines = (stdout) => stdout.split('\n').flatMap((line) => {
  try { return line.startsWith('{') ? [JSON.parse(line)] : []; } catch { return []; }
});
const sum = (...n) => n.reduce((a, b) => a + (b || 0), 0);

// Each parser returns { output, tokens: {input, output}, error }. input includes cached tokens.
export const parsers = {
  claude(stdout) {
    const r = jsonLines(stdout).findLast((e) => e.type === 'result');
    if (!r) return { output: '', tokens: null, error: 'no result event' };
    const u = r.usage || {};
    return {
      output: r.result || '',
      tokens: { input: sum(u.input_tokens, u.cache_creation_input_tokens, u.cache_read_input_tokens), output: sum(u.output_tokens) },
      error: r.is_error || r.subtype !== 'success' ? r.result || r.subtype : null,
    };
  },
  codex(stdout) {
    const events = jsonLines(stdout);
    const done = events.findLast((e) => e.type === 'turn.completed');
    const message = events.findLast((e) => e.type === 'item.completed' && e.item?.type === 'agent_message');
    const failed = events.findLast((e) => e.type === 'turn.failed' || e.type === 'error');
    return {
      output: message?.item.text || '',
      tokens: done ? { input: sum(done.usage?.input_tokens), output: sum(done.usage?.output_tokens) } : null,
      error: done ? null : failed?.error?.message || failed?.message || 'turn did not complete',
    };
  },
  opencode(stdout) {
    let text = [], tokens = null, reason = null, error = null;
    for (const e of jsonLines(stdout)) {
      if (e.type === 'step_start') text = [];
      else if (e.type === 'text') text.push(e.part.text);
      else if (e.type === 'error') error = e.error?.message || 'error';
      else if (e.type === 'step_finish') {
        const t = e.part.tokens || {};
        reason = e.part.reason;
        tokens = {
          input: sum(tokens?.input, t.input, t.cache?.read, t.cache?.write),
          output: sum(tokens?.output, t.output, t.reasoning),
        };
      }
    }
    return { output: text.join(''), tokens, error: error || (reason === 'stop' ? null : `did not finish (${reason || 'no output'})`) };
  },
};

// The session a CLI event belongs to, so a dashboard can nest the call under the run's parent session.
const sessionIds = {
  claude: (e) => e.session_id,
  codex: (e) => (e.type === 'thread.started' ? e.thread_id : undefined),
  opencode: (e) => e.sessionID,
};

// Windows: npm's opencode is a .cmd shim, which spawn cannot run without a shell. Find the exe behind it.
function opencodeExe() {
  if (process.platform !== 'win32') return 'opencode';
  for (const dir of (process.env.PATH || '').split(delimiter)) {
    if (existsSync(join(dir, 'opencode.exe'))) return join(dir, 'opencode.exe');
    const npm = join(dir, 'node_modules/@opencode/cli/bin/opencode.exe');
    if (existsSync(npm)) return npm;
  }
  return 'opencode';
}

export const TOOLS = {
  claude(step) {
    const tools = ['Read', 'Glob', 'Grep', ...(step.write ? ['Edit', 'Write'] : []), ...(step.skill ? ['Skill'] : [])];
    const args = ['-p', '--output-format', 'stream-json', '--verbose', '--tools', tools.join(','),
      '--strict-mcp-config', '--permission-prompts', 'none', '--permission-mode', step.write ? 'acceptEdits' : 'dontAsk'];
    if (step.skill) args.push('--allowedTools', `Skill(${step.skill})`);
    if (step.model) args.push('--model', step.model);
    return { cmd: 'claude', args };
  },
  codex(step) {
    const args = ['exec', '--json', '--skip-git-repo-check', '-s', step.write ? 'workspace-write' : 'read-only',
      '-c', 'approval_policy="never"'];
    if (step.model) args.push('-m', step.model);
    return { cmd: 'codex', args: [...args, '-'] };
  },
  opencode(step) {
    const rule = (action, effect, resource = '*') => ({ action, resource, effect });
    const permissions = [
      rule('*', 'deny'), rule('read', 'allow'), rule('glob', 'allow'), rule('grep', 'allow'),
      rule('read', 'deny', '*.env'), rule('read', 'deny', '*.env.*'),
      ...(step.write ? [rule('edit', 'allow')] : []),
      ...(step.skill ? [rule('skill', 'allow', step.skill)] : []),
    ];
    const args = ['run', '--standalone', '--format', 'json', '--agent', 'flow'];
    if (step.model) args.push('--model', step.model);
    return {
      cmd: opencodeExe(),
      args,
      env: {
        OPENCODE_CONFIG_CONTENT: JSON.stringify({ agents: { flow: { mode: 'primary', permissions } } }),
        OPENCODE_DISABLE_PROJECT_CONFIG: '1', // a project config must not widen the permissions
      },
    };
  },
};

// Ends a program and what it started. It blocks on purpose: only this thread can release the pid of a child that
// ended, so until it is done no other program can have that pid.
// ponytail: a grandchild whose own parent has ended is not found; that needs a job object or a cgroup.
function killTree(child) {
  if (!child.pid || child.exitCode !== null || child.signalCode !== null) return;
  if (process.platform === 'win32') {
    const taskkill = join(process.env.SystemRoot || 'C:\\Windows', 'System32', 'taskkill.exe');
    spawnSync(taskkill, ['/T', '/F', '/PID', String(child.pid)], { stdio: 'ignore', windowsHide: true, timeout: 10_000 });
  } else {
    const { stdout } = spawnSync('ps', ['-A', '-o', 'pid=', '-o', 'ppid='], { encoding: 'utf8', timeout: 10_000 });
    const all = (stdout || '').split('\n').map((line) => line.trim().split(/\s+/).map(Number));
    const tree = [child.pid];
    for (const parent of tree) tree.push(...all.filter(([, ppid]) => ppid === parent).map(([pid]) => pid));
    for (const pid of tree) try { process.kill(pid, 'SIGKILL'); } catch { /* it has just ended */ }
  }
  child.kill('SIGKILL'); // if the tool above is missing or failed
}

export function exec({ cmd, args, env }, prompt, cwd, onStdout, stop) {
  return new Promise((resolve) => {
    const done = (result) => { stop?.removeEventListener('abort', end); resolve(result); };
    // Not "close": a program that is left over can hold the pipes open.
    const gone = () => { child.stdout.destroy(); child.stderr.destroy(); done({ stdout, stderr, code: null }); };
    const end = () => {
      if (child.exitCode !== null || child.signalCode !== null) return gone();
      child.once('exit', gone);
      killTree(child);
    };
    stop?.addEventListener('abort', end);
    let stdout = '', stderr = '';
    // ponytail: fixed 30 minute limit per agent, make it a step field if a real step needs longer
    const child = spawn(cmd, args, { cwd, env: { ...process.env, ...env, PWD: cwd }, windowsHide: true, timeout: 30 * 60_000 });
    child.stdout.setEncoding('utf8').on('data', (d) => { stdout += d; onStdout(d); });
    child.stderr.setEncoding('utf8').on('data', (d) => { stderr += d; });
    child.on('error', (e) => done({ stdout, stderr: `${stderr}${e.message}`, code: -1 }));
    child.on('close', (code) => done({ stdout, stderr, code }));
    child.stdin.on('error', () => {}); // child exited before reading: "close" reports it
    child.stdin.end(prompt);
  });
}

// ---------- run ----------

// Readers poll this file while the run is going: replace it whole so they never see half of it.
export function writeJson(path, data) {
  const text = JSON.stringify(data, null, 2);
  writeFileSync(`${path}.tmp`, text);
  try { renameSync(`${path}.tmp`, path); } catch { writeFileSync(path, text); } // Windows: a reader can block the rename
}

export function createCall({ cwd, dir, rows, save = () => {}, log = console.log, run = exec, stop }) {
  mkdirSync(join(dir, 'calls'), { recursive: true });
  let n = 0;
  return async (step, prompt) => {
    if (stop?.aborted) throw new Error(STOPPED);
    const name = `${String(++n).padStart(2, '0')}-${step.id}`;
    const file = (ext) => join(dir, 'calls', `${name}.${ext}`);
    const row = { call: name, tool: step.tool, model: step.model || 'default', status: 'running', sessionId: null, input: null, output: null, seconds: 0, started: Date.now() };
    rows.push(row);
    save();
    writeFileSync(file('prompt.txt'), prompt);
    log(`> ${name} [${step.tool}] running`);
    const start = row.started;
    let partial = '';
    const onStdout = (chunk) => {
      if (row.sessionId) return;
      const complete = (partial + chunk).split('\n');
      partial = complete.pop();
      const id = jsonLines(complete.join('\n')).map(sessionIds[step.tool]).find(Boolean);
      if (id) { row.sessionId = id; save(); }
    };
    const { stdout, stderr, code } = await run(TOOLS[step.tool](step), prompt, cwd, onStdout, stop);
    const stopped = !!stop?.aborted;
    const parsed = parsers[step.tool](stdout);
    let error = stopped ? STOPPED : parsed.error || (code !== 0 ? `exit code ${code}` : null);
    let verdict;
    if (!error && step.verdict) {
      try { verdict = parseVerdict(parsed.output); } catch (e) { error = e.message; }
    }
    if (error && !stopped && code !== 0 && !stdout.trim()) error = stderr.trim().split('\n').pop() || error;
    Object.assign(row, {
      status: stopped ? 'stopped' : error ? 'failed' : 'ok',
      input: parsed.tokens?.input ?? null,
      output: parsed.tokens?.output ?? null,
      seconds: Math.round((Date.now() - start) / 100) / 10,
      ...(verdict && { verdict }),
      ...(error && !stopped && { error }),
    });
    writeFileSync(file('output.txt'), parsed.output);
    writeFileSync(file('raw.jsonl'), stdout);
    if (stderr) writeFileSync(file('stderr.txt'), stderr);
    writeFileSync(file('json'), JSON.stringify(row, null, 2));
    save();
    log(`${error ? 'x' : '+'} ${name} ${row.status} ${row.seconds}s in=${row.input ?? '?'} out=${row.output ?? '?'}${verdict ? ` pass=${verdict.pass}` : ''}${error ? `: ${error}` : ''}`);
    if (stopped) throw new Error(STOPPED);
    if (error) throw new Error(`Step "${step.id}" failed: ${error}`);
    return { output: parsed.output, verdict };
  };
}

// The folder of the dashboard (src/auth.rs). Its server looks there for runs, and keeps the saved flows there.
function dashboardFolder(env, platform, home) {
  const base = platform === 'win32' ? env.LOCALAPPDATA || join(home, 'AppData', 'Local') : join(home, '.local', 'state');
  return join(base, 'agent-dashboard');
}
export const runsFolder = (env = process.env, platform = process.platform, home = homedir()) => join(dashboardFolder(env, platform, home), 'flows');
export const savedFolder = (env = process.env, platform = process.platform, home = homedir()) => join(dashboardFolder(env, platform, home), 'workflows');

// A saved name wins over a file of that name. Anything else is a path.
export function findFlow(given, folder = savedFolder()) {
  const saved = NAME.test(given) && join(folder, `${given}.json`);
  return saved && existsSync(saved) ? { path: saved, name: given } : { path: resolve(given), name: null };
}

// While run() goes, the summary is written every beat, so a reader can tell a killed runner from a slow step.
// A file "stop" beside the summary ends the run: the dashboard writes it, and never has to trust a pid from a file.
export async function record(summary, path, run, beat = 10_000) {
  const save = () => writeJson(path, summary);
  summary.finished = null;
  save();
  const stop = new AbortController(), marker = join(dirname(path), 'stop');
  const timers = [setInterval(save, beat), setInterval(() => { if (existsSync(marker)) stop.abort(); }, 300)];
  try {
    await run(save, stop.signal);
  } catch (e) {
    summary.stopped = stop.signal.aborted;
    summary.error = summary.stopped ? STOPPED : e.message;
  } finally {
    timers.forEach(clearInterval);
    summary.finished = Date.now();
    save();
  }
}

async function main(argv) {
  const args = [...argv];
  const option = (name) => {
    const at = args.indexOf(name);
    return at < 0 ? null : args.splice(at, 2)[1] || '';
  };
  const readFlow = ({ path }) => {
    const flow = JSON.parse(readFileSync(path, 'utf8'));
    validate(flow);
    return flow;
  };
  if (args[0] === '--check' && args.length === 2) {
    readFlow(findFlow(args[1]));
    return console.log('Valid.');
  }
  const cwd = resolve(option('--cwd') ?? '.');
  // The dashboard names the run, so that it knows which one it started.
  const id = option('--run-id') ?? new Date().toISOString().replace(/[:.]/g, '-');
  const [given, input] = args;
  if (args.length !== 2 || !/^[\w-]+$/.test(id)) throw new Error('Usage: node flows/run.mjs <flow.json or saved name> "<task>" [--cwd dir]\n       node flows/run.mjs --check <flow.json or saved name>');
  if (!existsSync(cwd)) throw new Error(`No such directory: ${cwd}`);
  const found = findFlow(given);
  const flow = readFlow(found);
  const dir = join(runsFolder(), id);
  const rows = [];
  const summary = { parentSessionId: process.env.CLAUDE_CODE_SESSION_ID || null, flow: found.path, name: found.name, task: input, cwd, pid: process.pid, started: Date.now(), error: null, calls: rows };
  mkdirSync(dir, { recursive: true });
  await record(summary, join(dir, 'summary.json'), (save, stop) => runFlow(flow, { input, call: createCall({ cwd, dir, rows, save, stop }) }));
  const { error } = summary;
  console.table(rows.map(({ call, tool, model, status, input, output, seconds }) => ({ call, tool, model, status, input, output, seconds })));
  console.log(`Saved: ${dir}`);
  if (error) throw new Error(error);
}

if (process.argv[1] && import.meta.url === pathToFileURL(realpathSync(process.argv[1])).href) {
  main(process.argv.slice(2)).catch((e) => {
    console.error(e.message);
    process.exitCode = 1;
  });
}
