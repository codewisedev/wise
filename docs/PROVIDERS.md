# Local agent adapters

Wise includes native Codex and Claude Code JSON-stream adapters, a deterministic fixture, a custom headless CLI adapter, and an ACP v1 stdio client. The initial Codex and Claude smoke tests are live-verified; other named executables below are integration recipes, not claims of live verification.

## Native adapters

- Codex: `codex --sandbox workspace-write exec --json -`; prompt on stdin. Resume uses `exec resume` and the saved thread ID.
- Claude Code: `claude --print --verbose --output-format stream-json --include-partial-messages --permission-mode default`; prompt on stdin. Resume uses the saved session ID.

The model field is supported by these two native adapters. No extra flags can override their permission defaults. Authenticate with each CLI before launching through Wise. The agent may fail when its configured permissions require an interactive decision that its headless interface cannot request; Wise reports the failure and retains the worktree.

## ACP agents

Create an agent, select ACP CLI, set its executable, and enter arguments as a JSON string array. Configure authentication and model selection through that agent's own CLI/settings. Wise negotiates ACP v1, creates or loads a session, streams updates, and presents tool-permission options explicitly in Runs & review. Resume requires the agent's negotiated `loadSession` capability.

Examples to verify against your installed CLI's help:

| Executable | Arguments |
| --- | --- |
| `zeroclaw` | `["acp"]` |
| `dim` | `["acp"]` |
| `devin` | `["acp"]` |
| `qodercli` / `qoderclicn` | `["acp"]` |
| `traecli` | `["acp", "serve"]` |
| `grok` | `["agent", "stdio"]` |
| `qwenpaw` | `["acp"]` |
| `mcode` | `["acp"]` |

ACP file-system and terminal client capabilities are not advertised. Providers must perform their own tools. Unsupported client methods return a protocol error. Authentication-required errors are surfaced; Wise does not silently launch an authentication flow or change permissions. Live steering is unsupported.

## Other headless CLIs

Custom CLI launches exactly the configured executable and argument array, with the prompt on stdin in the isolated worktree. It captures stdout/stderr, supports cancellation and review, and preserves malformed JSON as text. Native model discovery, structured usage, session resume, and live steering are unsupported for this generic adapter.

CLIs requiring positional prompts, an interactive terminal, a proprietary app-server protocol, or client-hosted filesystem/terminal tools need a dedicated adapter. Do not select ACP merely because a provider is present in the reference product. Unsupported native providers are tracked in FEATURES.md; generic transport support does not establish provider parity.

Protocol reference: https://agentclientprotocol.com/protocol/v1/overview
