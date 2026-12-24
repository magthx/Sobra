# sobra

English | [Español](README.es.md) | [简体中文](README.zh-CN.md)

[![ci](https://github.com/magthx/Sobra/actions/workflows/ci.yml/badge.svg)](https://github.com/magthx/Sobra/actions/workflows/ci.yml) [![license: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

Finds the dev processes that outlived whatever started them (MCP servers, dev servers, headless browsers, agent shells) and stops the ones you choose. Works on Windows, Linux and macOS.

![sobra listing two leftover processes and stopping them](assets/demo.gif)

## Install

Download the archive for your system from the [latest release](https://github.com/magthx/Sobra/releases/latest), extract it and run `sobra`.

| System | Archive |
|---|---|
| Windows x64 | `sobra-x86_64-pc-windows-msvc.zip` |
| Linux x64 | `sobra-x86_64-unknown-linux-musl.tar.gz` |
| macOS, Apple silicon | `sobra-aarch64-apple-darwin.tar.gz` |
| macOS, Intel | `sobra-x86_64-apple-darwin.tar.gz` |

`SHA256SUMS` in the release lists the checksum of each archive. The binaries are not code-signed: Windows SmartScreen may warn, and on macOS you may need `xattr -d com.apple.quarantine sobra`.

Or build it with [Rust](https://rustup.rs):

```
cargo install --git https://github.com/magthx/Sobra --locked
```

## Use

```
sobra                        list leftovers; closes nothing
sobra stop                   review leftovers and confirm each one
sobra stop <PID>...          stop only these, with confirmation
sobra stop <PID>... --yes    stop only these, without asking
sobra --full                 show whole command lines, credentials redacted
```

```
    PID   MEMORY  AGE  WHAT
   6036   125 MB   3h  dev server
                      cmd.exe vite.cmd
                      C:\work\shop
```

Exit code: 0 on success, 1 if something could not be done, 2 for wrong arguments.

## Agents

A leftover is attributed to an agent in two ways: by an environment variable the agent sets on what it launches, and by names in the command line.

| Agent | Variable | Command line |
|---|---|---|
| Claude Code | `CLAUDECODE` | `.claude`, `claude-code` |
| Codex | `CODEX_THREAD_ID`, `CODEX_SANDBOX` | `.codex`, `@openai/codex` |
| Gemini CLI | `GEMINI_CLI` | `.gemini`, `gemini-cli` |
| Cursor | `CURSOR_AGENT` | `.cursor`, `cursor-agent` |
| Copilot CLI | `COPILOT_CLI` | `.copilot`, `@github/copilot` |
| OpenCode | `OPENCODE` | `opencode` |
| Aider | | `aider` |
| Windsurf | | `.codeium` |

Only Claude Code has been tried with a real session. The other rows rest on each tool's documentation or community reports and on simulated processes; variable names can change between versions. Only the names of variables are read, never their values.

Because these variables are inherited, anything you start from a shell an agent opened is attributed to that agent too.

## Safety

- Listing never closes anything.
- `stop` asks for each process tree; anything other than `y` or `yes` keeps it.
- `--yes` only works with explicit PIDs, so there is no "stop everything" switch.
- Right before stopping, the list is read again. A process that changed or got a parent is left alone.
- The tree sobra is running in is never stopped.
- Applications such as `explorer.exe`, terminals and editors are never listed as leftovers.
- Only processes of your own user are considered. Administrator rights are not needed.
- Arguments are hidden by default; control characters are removed from the output.

**On Windows stopping is forced** (`taskkill /F`): unsaved state is lost. On Linux and macOS processes get `SIGTERM` first and are forced only if they stay.

System services (systemd, launchd) are not treated as leftovers.

## Limits

- Only a dev process or a headless browser can head a leftover. An orphaned application or agent binary is not listed, nor is what still runs under it.
- "Orphan" means the parent no longer exists. A server you detached on purpose also shows up, and so can a terminal whose launcher was closed or restarted. Read before you confirm.
- Which agent session started a process cannot be recovered after the parent is gone.
- Matching is by program name, command line and agent variables, so expect some misses and false positives.
- `--full` redaction is best-effort: `-p password` and bare secrets get through. Check the output before sharing it.
- Tried with a force-closed Claude Code session on Windows: its stdio MCP server exited with it, while the background web server and the running shell command stayed behind and were found. Other agents have not been tried.
- Linux and macOS are covered by automated tests on GitHub's runners, not by daily use. A systemd older than 248 does not mark its services, so read before you confirm.

## Tests

```
cargo test
cargo build --release
python tests/battery.py      # Windows
python3 tests/unix.py        # Linux, macOS
```

Both start real processes, run sobra against them and stop them; they need Python and Node.

## License

MIT
