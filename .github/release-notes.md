First release. Finds the dev processes that outlived whatever started them and stops the ones you choose.

- `sobra` lists, `sobra stop` asks before stopping each process tree.
- Recognises leftovers from Claude Code, Codex, Gemini CLI, Cursor, Copilot CLI, OpenCode, Aider and Windsurf. Only Claude Code has been tried with a real session.
- Windows, Linux and macOS. Linux and macOS are covered by automated tests, not by daily use. The Intel macOS build is compiled but not run by the tests.
- Binaries are not code-signed. Check them against `SHA256SUMS`.
