"""End-to-end checks on Linux and macOS. Exit code 1 if anything fails."""
import os, re, shutil, signal, subprocess as sp, sys, tempfile, time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SOBRA = os.environ.get("SOBRA") or os.path.join(ROOT, "target", "release", "sobra")
H = tempfile.mkdtemp(prefix="sobra prueba ")
NODE, PY = shutil.which("node"), sys.executable
for var in ["CLAUDECODE", "CODEX_THREAD_ID", "CODEX_SANDBOX", "GEMINI_CLI", "CURSOR_AGENT", "OPENCODE", "COPILOT_CLI"]:
    os.environ.pop(var, None)
for f in ["mcp-server.js", "build.js"]:
    open(os.path.join(H, f), "w").write("setTimeout(()=>{},120000)\n")
open(os.path.join(H, "mcp_server.py"), "w").write("import time; time.sleep(120)\n")
open(os.path.join(H, "stubborn-mcp.py"), "w").write(
    "import signal,time; signal.signal(signal.SIGTERM, signal.SIG_IGN); time.sleep(120)\n")
started, results = [], []

def orphan(cmd, **env):
    """Start cmd from a parent that exits at once; return its PID."""
    code = ("import subprocess as s,sys;print(s.Popen(sys.argv[1:],stdin=s.DEVNULL,stdout=s.DEVNULL,"
            "stderr=s.DEVNULL,start_new_session=True).pid)")
    pid = int(sp.check_output([PY, "-I", "-c", code, *cmd], cwd=H, env={**os.environ, **env}))
    started.append(pid)
    return pid

def alive(pid):
    state = sp.run(["ps", "-o", "state=", "-p", str(pid)], capture_output=True, text=True).stdout.strip()
    return bool(state) and not state.startswith("Z")

def sobra(*a, answer=""):
    return sp.run([SOBRA, *a], input=answer, capture_output=True, text=True)

def listed():
    r = sobra()
    assert r.returncode == 0, r.stderr
    return {int(m[1]): m[2] for m in re.finditer(r"^\s*(\d+)\s+\d+ MB\s+\d+[mhd]\s+(.+?)\s*$", r.stdout, re.M)}

def check(name, ok, note=""):
    results.append(ok)
    print(f"{'OK ' if ok else 'MAL'} | {name} | {note}")

try:
    node_mcp = orphan([NODE, "mcp-server.js"])
    py_mcp = orphan([PY, "mcp_server.py"])
    shell = orphan(["/bin/sh", "-c", f'"{NODE}" mcp-server.js; true'])
    codex = orphan([NODE, "build.js"], CODEX_THREAD_ID="x")
    stubborn = orphan([PY, "stubborn-mcp.py"])
    plain = orphan([NODE, "build.js"])
    live = sp.Popen([NODE, "mcp-server.js"], cwd=H); started.append(live.pid)
    time.sleep(3)
    found = listed()
    for name, pid, want in [("node mcp", node_mcp, "MCP server"), ("python mcp", py_mcp, "MCP server"),
                            ("sh > node mcp", shell, "MCP server"), ("lanzado por Codex", codex, "Codex"),
                            ("ignora SIGTERM", stubborn, "MCP server"), ("sin pista", plain, None),
                            ("padre vivo", live.pid, None)]:
        check(name, alive(pid) and found.get(pid) == want, f"obtuvo {found.get(pid)}")

    check("'n' no detiene", sobra("stop", str(node_mcp), answer="n\n").returncode == 0 and alive(node_mcp))
    for name, pid in [("detiene node", node_mcp), ("detiene arbol sh > node", shell), ("fuerza si ignora SIGTERM", stubborn)]:
        r = sobra("stop", str(pid), "--yes")
        time.sleep(1)
        check(name, r.returncode == 0 and not alive(pid), r.stdout.strip().splitlines()[-2:])

    # A service is started on purpose and must never be listed.
    if sys.platform == "darwin":
        label = f"sobra.test.{os.getpid()}"
        ok = sp.run(["launchctl", "submit", "-l", label, "--", NODE, os.path.join(H, "mcp-server.js")]).returncode == 0
        time.sleep(3)
        rows = [l.split() for l in sp.check_output(["launchctl", "list"], text=True).splitlines()]
        pid = next((int(r[0]) for r in rows if r[-1] == label and r[0].isdigit()), None)
        check("servicio launchd no sale", bool(ok and pid) and pid not in listed(), f"pid {pid}")
        sp.run(["launchctl", "remove", label])
    else:
        unit = f"sobra-test-{os.getpid()}"
        r = sp.run(["systemd-run", "--user", f"--unit={unit}", NODE, os.path.join(H, "mcp-server.js")], capture_output=True, text=True)
        if r.returncode:
            print(f"SIN PROBAR | servicio systemd | {r.stderr.strip()[:120]}")
        else:
            time.sleep(3)
            pid = int(sp.check_output(["systemctl", "--user", "show", "-p", "MainPID", "--value", unit], text=True))
            check("servicio systemd no sale", pid > 0 and pid not in listed(), f"pid {pid}")
            sp.run(["systemctl", "--user", "stop", unit])
finally:
    for p in started:
        if alive(p):
            try: os.killpg(p, signal.SIGKILL)
            except OSError:
                try: os.kill(p, signal.SIGKILL)
                except OSError: pass
    shutil.rmtree(H, ignore_errors=True)

print(f"{len(results)} comprobaciones, {results.count(False)} fallos")
sys.exit(0 if all(results) else 1)
