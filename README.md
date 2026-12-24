# sobra

Lists dev processes that outlived whatever started them: MCP servers, dev servers, headless browsers, agent shells.

This is a prototype. It **only lists**; it never closes anything.

```
cargo run --release
```

By default only the program and the script it runs are shown. `cargo run --release -- --full` shows whole command lines.

Run it as your normal user; it does not need administrator rights.

## Tests

```
cargo test
cargo build --release
python tests/battery.py
```

The battery starts real processes (orphans, force-closed agents, fake credentials), runs sobra against them and stops them. Windows only; needs Python and Node.

## Limits

- "Orphan" means the parent no longer exists. A server you detached on purpose also shows up.
- Which agent session started it cannot be recovered after the parent is gone.
- Matching is by name and command line, so expect some misses and false positives.
- Credentials in printed command lines are hidden on a best-effort basis. Check the output before sharing it.
- Tested on Windows only.
