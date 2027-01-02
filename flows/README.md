# Flows

Run one flow file across the Claude Code, Codex and opencode CLIs, headless.

```
node flows/run.mjs flows/feature.json "add a --version flag" --cwd F:\path\to\project
node flows/run.mjs feature "add a --version flag"      # a flow saved on the Workflows page, by name
node flows/run.mjs --check feature                     # only checks it
node --test flows/run.test.mjs
```

The Workflows page of the dashboard edits, starts and lists flows. It keeps them in `<dashboard folder>/workflows/<name>.json`, with the places on its canvas beside them in `<name>.places.json`. The dashboard also writes this runner to `<dashboard folder>/runner/run.mjs`, so the repository is not needed: `node "<dashboard folder>/runner/run.mjs" <name> "<task>" --cwd dir`. The rules of a flow file are in `validate.mjs`, which the page loads too.

## Flow file

`{"steps":[ ... ]}`. Each entry is one of:

| Entry | Meaning |
|---|---|
| `{"id","tool","prompt"}` | one agent; `tool` is `claude`, `codex` or `opencode` |
| `{"parallel":[agent, ...]}` | run together, wait for all; at most one `write:true` |
| `{"loop":{"max":2,"until":"review.pass","steps":[...]}}` | repeat until true; stops with an error after `max` rounds |
| `{"if":"!review.pass","then":[...]}` | run only when true |

Optional agent fields: `model` (passed to that CLI), `skill` (the agent is told to load it), `write` (may edit files in `--cwd`; default is read-only), `verdict` (must end with `{"pass":bool,"issues":string}`, otherwise the step fails).

Prompts can use `{input}` (the task), `{stepId}` (that step's output), `{stepId.pass}` and `{stepId.issues}`. A reference must point to a step that has surely run. The flow is checked completely before anything starts.

## Results

Each run writes `<dashboard folder>/flows/<time>/` (`%LOCALAPPDATA%\\agent-dashboard` on Windows, `~/.local/state/agent-dashboard` elsewhere): `summary.json`, and per call the prompt, output, tokens, duration, status and raw CLI events. Input tokens include cached tokens. There is no resume.

To stop a run, use **Stop** on the Workflows page, or create an empty file `stop` in the folder of the run. The runner looks for it while it runs, ends its agents with everything they started, starts no more steps, and writes `"stopped": true`. A runner that hangs or was killed cannot do that: the page then says so, and agents that are left have to be ended by hand.

If `CLAUDE_CODE_SESSION_ID` is set, as inside Claude Code, the dashboard lists the steps as sub-agents of that session. Every run is under **All runs** on the Workflows page.

## Permissions

| | read-only | `write: true` |
|---|---|---|
| claude | Read, Glob, Grep; no MCP | plus Edit, Write (no shell) |
| codex | `read-only` sandbox | `workspace-write` sandbox |
| opencode | read, glob, grep; `.env` denied | plus edit (no shell) |

Your own CLI config (hooks, instructions, plugins) still applies. For codex, MCP servers from `config.toml` also stay on, and the sandbox does not cover them.
