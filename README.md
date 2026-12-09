# Agent Arboretum

Local desktop viewer for the conversation logs your coding agents have already written to disk. Reads [Codex CLI](https://github.com/openai/codex) (`~/.codex/sessions/`), [Claude Code](https://github.com/anthropics/claude-code) (`~/.claude/projects/`), and Antigravity CLI / `agy` (`~/.gemini/antigravity-cli/conversations/`) histories, indexes them into a local SQLite cache, and renders each fork family as a navigable graph.

## Requirements

- **Rust** >= 1.80 (stable)
- **Node** >= 20
- **wezterm** (optional, only needed for in-app Resume / Fork actions)

## Build

```sh
npm install              # picks up @tauri-apps/cli
npm --prefix ui install  # UI deps
npm run dev              # tauri dev
npm run build            # release binary at target/release/agent-arboretum-tauri
```
