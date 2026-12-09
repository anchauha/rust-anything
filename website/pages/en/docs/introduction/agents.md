---
title: Set up your agent
description: rust-anything setup registers the MCP server and the workflow skill with Claude Code, Codex, Cursor, Gemini CLI and OpenCode.
---

# Set up your agent

```sh
rust-anything setup
```

`setup` adds the MCP server to each agent it finds and installs the workflow skill where the agent reads skills. It keeps your other settings, is safe to run again, and `--remove` undoes it.

## Works with

| Agent | `rust-anything setup` adds |
| --- | --- |
| Claude Code | MCP server in `~/.claude.json`, skill in `~/.claude/skills/` |
| Codex | MCP server in `~/.codex/config.toml`, skill in `~/.codex/skills/` |
| Cursor | MCP server in `~/.cursor/mcp.json` |
| Gemini CLI | MCP server in `~/.gemini/settings.json` |
| OpenCode | MCP server in `~/.config/opencode/opencode.json`, skill in `~/.config/opencode/skills/` |
| Any other MCP client | add `rust-anything mcp` as a stdio server by hand (below) |

**Community integrations** (not maintained by Rust Anything): [dsh-rust-anything](https://github.com/lonyness/dsh-rust-anything) by [@lonyness](https://github.com/lonyness) runs Rust Anything inside DeepSeek Harness. It ships its own pinned copy of the engine (currently 3.3.0).

Before changing a file that exists, `setup` saves a copy beside it (`<file>.rust-anything.bak`). `setup --remove` takes out only rust-anything's entries; the copies it saved stay until you delete them.

## The MCP server

`rust-anything mcp` serves every step as an MCP tool over stdio: `go`, `profile`, `analyze`, `bridge`, `refresh`, `record`, `explore`, `build`, `diff`, `bench`, `shadow`, `gate`, `enable`, `disable`, `report`, `rules`, `fuzz`, `map`, `log`, `cases`, `package` and `selftest`; for a whole app `app_record`, `app_replay`, `app_front_door`, `app_wire`, `app_lift` and `app_drift`; for the obligation registry `obligations`, `obligations_check` and `obligations_fallbacks`; and for a new app `new` and `spec_check`. An answer over the delivery budget (32,768 bytes) comes as a summary with `delivery` facts, and `result` reads the rest of it by JSON pointer, `match` and pages. Every tool, its parameters and what it may touch: [MCP tools](/docs/reference/mcp-tools). The server also offers two prompts, `port_unit` and `port_whole_app`, built from the skill.

To add the MCP server to one project by hand instead:

**.mcp.json**
```json
{ "mcpServers": { "rust-anything": { "command": "rust-anything", "args": ["mcp"] } } }
```

## The skill

The workflow skill ([`skills/rust-anything/SKILL.md`](https://github.com/erkamyaman/rust-anything/blob/main/skills/rust-anything/SKILL.md)) tells the agent how to run the loop: profile, plan and stop for approval, port one unit, prove it, ship it behind a shadow, and call it done only when `gate` passes. For a whole app it follows [`whole-app.md`](https://github.com/erkamyaman/rust-anything/blob/main/skills/rust-anything/whole-app.md); see [Port a whole app](/docs/whole-apps/overview). For a new app, with nothing to port, it follows [`new-app.md`](https://github.com/erkamyaman/rust-anything/blob/main/skills/rust-anything/new-app.md): `rust-anything new` starts the app with a spec, the user approves its cases with `spec approve`, and `spec check` decides when it is done.

## Claude Code plugin

```text
/plugin marketplace add erkamyaman/rust-anything
/plugin install rust-anything@rust-anything
```

The plugin brings the MCP server and the skill; the CLI must be on your `PATH`.
