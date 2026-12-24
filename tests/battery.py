"""End-to-end checks of the sobra binary against real processes. Windows only.

Exit code 1 if anything fails. "LIM" rows are documented limits and do not fail the run.
"""
import ctypes, json, os, re, shutil, subprocess as sp, sys, tempfile, time

if os.name != "nt":
    sys.exit("battery.py: Windows only")
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SOBRA = os.environ.get("SOBRA") or os.path.join(ROOT, "target", "release", "sobra.exe")
# Spaces and accents on purpose.
H = tempfile.mkdtemp(prefix="sobra prueba ñ ")
NODE, PY = shutil.which("node"), sys.executable
PYW = os.path.join(os.path.dirname(PY), "pythonw.exe")
EDGE = next((p for v in ("ProgramFiles", "ProgramFiles(x86)") if os.environ.get(v)
             for p in [os.path.join(os.environ[v], "Microsoft", "Edge", "Application", "msedge.exe")]
             if os.path.exists(p)), None)
if not NODE or not os.path.exists(SOBRA):
    sys.exit("battery.py: needs node on PATH and a release build of sobra")
NOWIN = sp.CREATE_NO_WINDOW
AGENT_VARS = {"CLAUDECODE": "Claude Code", "CODEX_THREAD_ID": "Codex", "GEMINI_CLI": "Gemini CLI",
              "CURSOR_AGENT": "Cursor", "OPENCODE": "OpenCode", "COPILOT_CLI": "Copilot CLI"}
for var in [*AGENT_VARS, "CODEX_SANDBOX"]:
    os.environ.pop(var, None)
quiet = dict(stdin=sp.DEVNULL, stdout=sp.DEVNULL, stderr=sp.DEVNULL, cwd=H)

for f in ["mcp-server.js", "vite.js", "vitest.js", "invite.js", "build.js", "mcp.js"]:
    open(os.path.join(H, f), "w").write("setTimeout(()=>{},120000)\n")
open(os.path.join(H, "mcp_server.py"), "w").write("import time; time.sleep(120)\n")

started, handles = [], []

def track(pid):
    """Remember a process to clean up. The open handle stops Windows from reusing its PID,
    so cleanup can never hit a program that is not ours."""
    handles.append(ctypes.windll.kernel32.OpenProcess(0x1000, False, pid))
    started.append(pid)

def orphan(cmd):
    """Start cmd from a parent that exits at once; return its PID."""
    code = ("import subprocess as s,sys,json;"
            "print(s.Popen(json.loads(sys.argv[1]),stdin=s.DEVNULL,stdout=s.DEVNULL,stderr=s.DEVNULL,"
            f"creationflags={NOWIN},cwd=sys.argv[2]).pid)")
    pid = int(sp.check_output([PY, "-I", "-c", code, json.dumps(cmd), H]))
    track(pid)
    return pid

def alive(pid):
    return str(pid) in sp.run(["tasklist", "/FI", f"PID eq {pid}", "/NH"], capture_output=True, text=True, errors="ignore").stdout.split()

def descendants(*roots):
    """The roots still running and everything under them. A "child" older than its parent only shares a reused PID."""
    rows = sp.check_output(["powershell", "-NoProfile", "-Command",
        "Get-CimInstance Win32_Process | ForEach-Object "
        "{ \"$($_.ProcessId) $($_.ParentProcessId) $($_.CreationDate.Ticks)\" }"], text=True)
    procs = [tuple(map(int, f)) for f in (row.split() for row in rows.split("\n")) if len(f) == 3]
    born = {pid: t for pid, _, t in procs}
    found = [r for r in roots if r in born]
    seen = set(found)
    for parent in found:
        new = [pid for pid, ppid, t in procs if ppid == parent and t >= born[parent] and pid not in seen]
        seen.update(new)
        found += new
    return found

def sobra(*a):
    out = sp.run([SOBRA, *a], capture_output=True).stdout.decode("utf-8", "replace")
    return out, {int(m[1]): m[2] for m in re.finditer(r"^\s*(\d+)\s+\d+ MB\s+\d+[mhd]\s+(.+?)\s*$", out, re.M)}

def agent(kind):
    """An 'agent' that starts an MCP server and is then force-closed. Returns the server PID."""
    pidfile = os.path.join(H, f"{kind}.pid")
    if os.path.exists(pidfile): os.remove(pidfile)
    if kind == "py":
        code = f"import subprocess as s,time;p=s.Popen([{NODE!r},'mcp-server.js'],creationflags={NOWIN});open({pidfile!r},'w').write(str(p.pid));time.sleep(120)"
        cmd = [PY, "-c", code]
    else:
        detached = "true" if kind == "node-detached" else "false"
        code = (f"const p=require('child_process').spawn(process.execPath,['mcp-server.js'],{{detached:{detached},stdio:'ignore',windowsHide:true}});"
                f"require('fs').writeFileSync({json.dumps(pidfile)},String(p.pid));setTimeout(()=>{{}},120000)")
        cmd = [NODE, "-e", code]
    a = sp.Popen(cmd, creationflags=NOWIN, **quiet)
    deadline = time.time() + 60  # CI runners can be slow to start a runtime.
    while not (os.path.exists(pidfile) and open(pidfile).read()):
        if a.poll() is not None or time.time() > deadline:
            a.kill()
            sys.exit(f"battery.py: the simulated '{kind}' agent never started its server (exit code {a.poll()})")
        time.sleep(0.1)
    child = int(open(pidfile).read()); track(child)
    time.sleep(1)
    a.kill(); a.wait()
    return child

results = []
def check(group, name, ok, note=""):
    results.append(("OK " if ok else "MAL", group, name, note))
def limit(name, still_there, note=""):
    results.append(("LIM" if still_there else "OK ", "limite", name, note))

try:
    cmdc = os.environ["COMSPEC"]
    expect = [  # name, command, expected label or None
        ("node mcp-server.js", [NODE, "mcp-server.js"], "MCP server"),
        ("python mcp_server.py", [PY, "mcp_server.py"], "MCP server"),
        ("node vite.js", [NODE, "vite.js"], "dev server"),
        ("python http.server", [PY, "-m", "http.server", "0", "--bind", "127.0.0.1"], "dev server"),
        ("cmd > cmd > node mcp", [cmdc, "/c", cmdc, "/c", NODE, "mcp.js"], "MCP server"),
        ("powershell > node vite", ["powershell", "-NoProfile", "-Command", "node vite.js"], "dev server"),
        ("node vitest.js (sin pista)", [NODE, "vitest.js"], None),
        ("node invite.js (sin pista)", [NODE, "invite.js"], None),
        ("node build.js (sin pista)", [NODE, "build.js"], None),
        ("ping con 'mcp' (no es dev)", [cmdc, "/c", "ping -n 100 127.0.0.1 >nul & rem x"], None),
    ]
    if os.path.exists(PYW):
        expect.append(("pythonw mcp_server.py", [PYW, "mcp_server.py"], "MCP server"))
    if EDGE:
        expect.append(("Edge headless", [EDGE, "--headless=new", "--remote-debugging-port=0",
                       f"--user-data-dir={os.path.join(H, 'edge')}", "about:blank"], "headless browser"))
    pids = [(n, orphan(c), e) for n, c, e in expect]
    live = sp.Popen([NODE, "mcp-server.js"], creationflags=NOWIN, **quiet); track(live.pid)
    agents = {k: agent(k) for k in ["py", "node-detached", "node-attached"]}
    tagged = []
    for var, name in AGENT_VARS.items():
        os.environ[var] = "1"
        tagged.append((name, orphan([NODE, "build.js"])))
        del os.environ[var]
    app = os.path.join(H, "desktop-app.exe")
    shutil.copy(NODE, app)
    open(os.path.join(H, "app.js"), "w").write(
        "require('child_process').spawn(process.argv[2],['mcp-server.js'],{stdio:'ignore',windowsHide:true});"
        "setTimeout(()=>{},120000)\n")
    desktop = orphan([app, "app.js", NODE])
    false_positive = orphan([NODE, "build.js", "--mode", "vite"])
    crowd = [orphan([NODE, "mcp-server.js"]) for _ in range(25)]
    time.sleep(3)
    out, found = sobra()
    for n, pid, e in pids:
        check("deteccion" if e else "no debe salir", n, alive(pid) and found.get(pid) == e, f"obtuvo {found.get(pid)}")
    check("no debe salir", "MCP con padre vivo", alive(live.pid) and live.pid not in found)
    for k, pid in agents.items():
        a = alive(pid)
        check("agente cerrado", k, (pid in found) == a, f"servidor vivo={a}, listado={pid in found}")
    check("no debe salir", "aplicacion huerfana con un MCP debajo", alive(desktop) and desktop not in found,
          f"obtuvo {found.get(desktop)}")
    for name, pid in tagged:
        check("por entorno", f"proceso lanzado por {name}", found.get(pid) == name, f"obtuvo {found.get(pid)}")
    missing = [p for p in crowd if found.get(p) != "MCP server"]
    detail = ""
    if missing:  # Say why: who holds the missing child's parent PID now?
        detail = sp.check_output(["powershell", "-NoProfile", "-Command",
            f"$all = Get-CimInstance Win32_Process; foreach ($id in {','.join(map(str, missing))}) {{ "
            "$c = $all | ? ProcessId -eq $id; $p = $all | ? ProcessId -eq $c.ParentProcessId; "
            "\"child $id born $($c.CreationDate.Ticks) parent $($c.ParentProcessId) held by "
            "$($p.Name) born $($p.CreationDate.Ticks)\" }"], text=True, errors="replace").strip()
    check("carga", "25 huerfanos a la vez", not missing, f"{25 - len(missing)}/25 {detail}")
    limit("node build.js --mode vite sale como dev server", false_positive in found)

    # Stopping. Always with explicit PIDs, so the battery never touches anything it did not start.
    def stop(*a, answer=""):
        return sp.run([SOBRA, "stop", *a], input=answer, capture_output=True, text=True, errors="replace")

    keep = orphan([NODE, "mcp-server.js"])
    tree = orphan([cmdc, "/c", cmdc, "/c", NODE, "mcp.js"])
    time.sleep(2)
    for label, args, answer, code in [
        ("respuesta 'n'", [str(keep)], "n\n", 0),
        ("sin entrada", [str(keep)], "", 0),
        ("Enter vacio", [str(keep)], "\n", 0),
        ("--yes sin PID", ["--yes"], "", 2),
        ("argumento mal escrito", [str(keep), "--yse"], "", 2),
    ]:
        r = stop(*args, answer=answer)
        check("no detiene", label, alive(keep) and r.returncode == code, f"codigo {r.returncode}")
    r = stop(str(live.pid), "--yes")
    check("no detiene", "PID con padre vivo", alive(live.pid) and r.returncode == 1, f"codigo {r.returncode}")
    r = stop(str(keep), answer="y\n")
    check("detiene", "respuesta 'y'", not alive(keep) and r.returncode == 0, f"codigo {r.returncode}")
    members = descendants(tree)
    r = stop(str(tree), "--yes")
    check("detiene", "arbol cmd > cmd > node", r.returncode == 0 and len(members) >= 3
          and not any(alive(p) for p in members), f"{len(members)} procesos")

    # sobra must refuse to stop the tree it is running in.
    report = os.path.join(H, "self.txt")
    host = orphan([PY, "-c", "import os,subprocess as s,time;time.sleep(1);"
        f"r=s.run([{SOBRA!r},'stop',str(os.getppid() if os.environ.get('X') else os.getpid()),'--yes'],capture_output=True,text=True);"
        f"open({report!r},'w').write(r.stdout);time.sleep(60)", "mcp"])
    time.sleep(5)
    text = open(report).read() if os.path.exists(report) else ""
    check("no detiene", "el arbol donde corre sobra", alive(host) and "skipped" in text)

    runs = [sobra()[1] for _ in range(10)]
    check("robustez", "10 ejecuciones iguales", all(r == runs[0] for r in runs))
    t = time.perf_counter()
    for _ in range(10): sobra()
    check("robustez", "tiempo medio", True, f"{(time.perf_counter()-t)*100:.0f} ms")

    secrets = [["--api-key=S3CRET"], ["--token", "S3CRET"], ["-u", "bob:S3CRET"], ["GITHUB_TOKEN=S3CRET"],
               ["--header", "Authorization: Bearer S3CRET"], ["postgres://bob:S3CRET@localhost/db"],
               ["glpat-S3CRET"], ["--password", "dos palabras S3CRET"], ["--password=dos palabras S3CRET"],
               ["\x1b[2J\x1b[31mFALSO"]]
    sp_ids = [(s, orphan([NODE, "mcp-server.js", *s])) for s in secrets]
    bare_ids = [(s, orphan([NODE, "mcp-server.js", *s])) for s in (["-p", "S3CRET"], ["S3CRET"])]
    time.sleep(2)
    short, _ = sobra()
    check("secretos", "salida normal sin secretos", "S3CRET" not in short)
    check("secretos", "salida normal sin escapes", "\x1b" not in short)
    full, _ = sobra("--full")
    check("secretos", "--full sin escapes", "\x1b" not in full)
    for s, pid in sp_ids[:-1] + bare_ids:
        m = re.search(rf"(?m)^\s*{pid}\s+\d+ MB.*\n\s+(.*)", full)
        line = m[1].strip() if m else ""
        shown = line[line.find("mcp-server.js"):]
        if s in (["-p", "S3CRET"], ["S3CRET"]):
            limit(f"--full muestra {' '.join(s)}", "S3CRET" in line, shown)
        else:
            check("--full", " ".join(s), bool(line) and "S3CRET" not in line, shown)
finally:
    # No /T: walk the tree ourselves so a reused PID cannot drag in someone else's process.
    for p in descendants(*started):
        sp.run(["taskkill", "/PID", str(p), "/F"], capture_output=True)

    time.sleep(1)
    shutil.rmtree(H, ignore_errors=True)

for status, group, name, note in results:
    print(f"{status} | {group:14} | {name} | {note}")
time.sleep(2)
left = [p for p in started if alive(p)]
failed = sum(r[0] == "MAL" for r in results)
print(f"{len(results)} comprobaciones, {failed} fallos, procesos sin cerrar: {len(left)} {left or ''}")
sys.exit(1 if failed or left else 0)
