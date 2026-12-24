# sobra

Finds the dev processes that outlived whatever started them (MCP servers, dev servers, headless browsers, agent shells) and stops the ones you choose.

## Install

Needs [Rust](https://rustup.rs).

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
   125 MB    3h  pid 6036  cmd.exe (3 proc)  dev server
           in  C:\\work\\shop
           cmd cmd.exe vite.cmd
```

Exit code: 0 on success, 1 if something could not be done, 2 for wrong arguments.

## Safety

- Listing never closes anything.
- `stop` asks for each process tree; anything other than `y` or `yes` keeps it.
- `--yes` only works with explicit PIDs, so there is no "stop everything" switch.
- Right before stopping, the list is read again. A process that changed or got a parent is left alone.
- The tree sobra is running in is never stopped.
- Only processes of your own user are considered. Administrator rights are not needed.
- Arguments are hidden by default; control characters are removed from the output.

**Stopping is forced** (`taskkill /F`): unsaved state in that process is lost.

## Limits

- "Orphan" means the parent no longer exists. A server you detached on purpose also shows up, and so can a terminal whose launcher was closed or restarted. Read before you confirm.
- Which agent session started a process cannot be recovered after the parent is gone.
- Matching is by name and command line, so expect some misses and false positives.
- `--full` redaction is best-effort: `-p password` and bare secrets get through. Check the output before sharing it.
- Tried with a force-closed Claude Code session on Windows: its stdio MCP server exited with it, while the background web server and the running shell command stayed behind and were found. Other agents have not been tried.
- Tested on Windows only. `stop` is disabled on other systems.

## Tests

```
cargo test
cargo build --release
python tests/battery.py
```

The battery starts real processes (orphans, force-closed agents, fake credentials), runs sobra against them and stops them. Windows only; needs Python and Node.
