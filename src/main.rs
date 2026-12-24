//! sobra: finds dev processes left behind by a parent that no longer exists, and stops them
//! only when asked.

use std::collections::{HashMap, HashSet};
use std::io::{IsTerminal, Write};
use std::process::ExitCode;
use sysinfo::{Pid, Process, ProcessRefreshKind, ProcessesToUpdate, Signal, System, UpdateKind};

/// Runtimes and tools that agents tend to launch.
const DEV_NAMES: &[&str] = &[
    "node", "bun", "deno", "uv", "uvx", "npm", "npx", "pnpm",
    "esbuild", "bash", "sh", "dash", "zsh", "pwsh", "powershell", "cmd",
    "chrome-headless-shell", "headless_shell",
];

/// Command-line fragments that make a leftover worth showing, with the label to print.
/// Matched as whole words. Order is priority: the first one found in a tree names it.
/// ponytail: an unrelated app using one of these words is still a false positive.
const MARKERS: &[(&str, &str)] = &[
    ("mcp", "MCP server"),
    ("fastmcp", "MCP server"),
    ("--headless", "headless browser"),
    ("playwright", "browser automation"),
    ("vite", "dev server"),
    ("next dev", "dev server"),
    ("webpack", "dev server"),
    ("http.server", "dev server"),
    ("runserver", "dev server"),
    ("uvicorn", "dev server"),
    (".claude", "Claude Code"),
    ("claude-code", "Claude Code"),
    (".codex", "Codex"),
    ("@openai/codex", "Codex"),
    (".gemini", "Gemini CLI"),
    ("gemini-cli", "Gemini CLI"),
    (".cursor", "Cursor"),
    ("cursor-agent", "Cursor"),
    (".copilot", "Copilot CLI"),
    ("@github/copilot", "Copilot CLI"),
    ("opencode", "OpenCode"),
    ("aider", "Aider"),
    (".codeium", "Windsurf"),
];

/// Variables an agent sets on what it launches. They are inherited, so they still name the
/// agent after it is gone, whatever the command line says. Only the names are read.
const AGENT_ENV: &[(&str, &str)] = &[
    ("CLAUDECODE", "Claude Code"),
    ("CODEX_THREAD_ID", "Codex"),
    ("CODEX_SANDBOX", "Codex"),
    ("GEMINI_CLI", "Gemini CLI"),
    ("CURSOR_AGENT", "Cursor"),
    ("OPENCODE", "OpenCode"),
    ("COPILOT_CLI", "Copilot CLI"),
];

fn agent_of<'a>(env: impl Iterator<Item = &'a str>) -> Option<&'static str> {
    env.filter_map(|var| {
        let (name, _) = var.split_once('=')?;
        AGENT_ENV.iter().position(|(key, _)| *key == name)
    })
    .min()
    .map(|i| AGENT_ENV[i].1)
}

struct Info {
    parent: Option<u32>,
    start: u64,
    name: String,
    cmd: String,
    args: Vec<String>,
    agent: Option<&'static str>,
}

/// Creation time in 100 ns units. Whole seconds are too coarse: a PID reused within the same
/// second would pass for the real parent, and `stop` could take a stranger down with a tree.
#[cfg(windows)]
fn created(pid: u32, secs: u64) -> u64 {
    use std::ffi::c_void;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn GetProcessTimes(process: *mut c_void, created: *mut u64, exited: *mut u64, kernel: *mut u64, user: *mut u64) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    // Seconds between 1601, where Windows counts from, and 1970.
    let fallback = (secs + 11_644_473_600) * 10_000_000;
    // SAFETY: the handle is checked before use and closed once; each out pointer is a valid
    // u64, which has the size of a FILETIME and at least its alignment.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return fallback;
        }
        let [mut start, mut exit, mut kernel, mut user] = [0u64; 4];
        let ok = GetProcessTimes(process, &mut start, &mut exit, &mut kernel, &mut user);
        CloseHandle(process);
        if ok == 0 { fallback } else { start }
    }
}

#[cfg(not(windows))]
fn created(_pid: u32, secs: u64) -> u64 {
    secs
}

/// The parent is gone, or (Unix) the process was handed to init.
/// A "parent" younger than its child is a reused PID, so the real parent is gone too.
fn is_orphan(p: &Info, all: &HashMap<u32, Info>) -> bool {
    let Some(ppid) = p.parent else { return !cfg!(windows) };
    match all.get(&ppid) {
        None => true,
        Some(parent) => {
            parent.start > p.start
                || (!cfg!(windows) && (ppid == 1 || parent.name == "systemd"))
        }
    }
}

/// Linux: systemd tells a service's main process its own PID.
fn is_systemd_service<'a>(pid: u32, mut env: impl Iterator<Item = &'a str>) -> bool {
    env.any(|v| v.strip_prefix("SYSTEMD_EXEC_PID=").is_some_and(|v| v == pid.to_string()))
}

/// macOS: PIDs that launchd runs as jobs. `launchctl list` prints "PID Status Label".
fn job_pids(launchctl_list: &str) -> HashSet<u32> {
    launchctl_list
        .lines()
        .filter(|l| !l.contains("application."))
        .filter_map(|l| l.split_whitespace().next()?.parse().ok())
        .collect()
}

fn launchd_jobs() -> Result<HashSet<u32>, String> {
    if !cfg!(target_os = "macos") {
        return Ok(HashSet::new());
    }
    // Without the job list a service could be mistaken for a leftover, so fail instead.
    match std::process::Command::new("/bin/launchctl").arg("list").output() {
        Ok(out) if out.status.success() => Ok(job_pids(&String::from_utf8_lossy(&out.stdout))),
        _ => Err("cannot read the launchd job list".into()),
    }
}

/// True if `word` appears in `text` without a letter or digit glued to either side,
/// so "vite" matches "bin/vite.js" but not "vitest" or "invite".
fn has_word(text: &str, word: &str) -> bool {
    let glued = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    text.match_indices(word).any(|(i, _)| {
        !glued(text[..i].chars().next_back()) && !glued(text[i + word.len()..].chars().next())
    })
}

/// Python ships under many names (python3, pythonw, python3.14t), so match the pattern.
fn is_dev(name: &str) -> bool {
    DEV_NAMES.contains(&name)
        || name.strip_prefix("python").is_some_and(|rest| {
            rest.chars().all(|c| c.is_ascii_digit() || ['.', 'w', 't'].contains(&c))
        })
}

/// Executable name, lowercased and without ".exe".
fn stem(name: &str) -> String {
    let name = name.to_lowercase();
    name.strip_suffix(".exe").map(str::to_string).unwrap_or(name)
}

/// Position in MARKERS of the best reason this process looks like a leftover.
fn rank(name: &str, cmd: &str) -> Option<usize> {
    let name = stem(name);
    let name = name.as_str();
    let cmd = cmd.to_lowercase().replace('\\', "/");
    // A headless browser is recognised by its flag, whatever the binary is called.
    let browser = ["chrome", "chromium", "msedge"].contains(&name) && has_word(&cmd, "--headless");
    if !browser && !is_dev(name) {
        return None;
    }
    MARKERS.iter().position(|(m, _)| has_word(&cmd, m))
}

/// Only a dev process (or a headless browser) may head a leftover tree. Applications such as
/// explorer.exe lose their parent by design, and their tree holds everything the user opened.
fn can_head(p: &Info) -> bool {
    is_dev(&stem(&p.name)) || rank(&p.name, &p.cmd).is_some()
}

/// Label for a whole process tree, and the process that earned it. A tree qualifies through a
/// command-line marker or because an agent launched one of its dev processes.
/// Independent of the order the processes come in.
fn why<'a>(tree: impl Iterator<Item = &'a Info>) -> Option<(String, &'a Info)> {
    let procs: Vec<&Info> = tree.collect();
    // Among equals, one whose script or module can be shown wins over a bare shell.
    let bare = |p: &Info| !summary(&p.args).contains(' ');
    let marked = procs
        .iter()
        .filter_map(|&p| Some((rank(&p.name, &p.cmd)?, p)))
        .min_by_key(|&(i, p)| (i, bare(p), &p.cmd));
    let launched = procs
        .iter()
        .filter_map(|&p| Some((p.agent.filter(|_| is_dev(&stem(&p.name)))?, p)))
        .min_by_key(|&(agent, p)| (bare(p), agent, &p.cmd));
    match (marked, launched) {
        (Some((i, p)), Some((agent, _))) if agent != MARKERS[i].1 => {
            Some((format!("{} ({agent})", MARKERS[i].1), p))
        }
        (Some((i, p)), _) => Some((MARKERS[i].1.to_string(), p)),
        (None, Some((agent, p))) => Some((agent.to_string(), p)),
        (None, None) => None,
    }
}

/// Program plus the script, package or module it runs. Every other argument is left out,
/// so secrets do not depend on `redact` recognising them.
fn summary(args: &[String]) -> String {
    const SCRIPTS: &[&str] = &[".js", ".mjs", ".cjs", ".ts", ".py", ".ps1", ".sh", ".cmd", ".exe"];
    let file = |a: &str| a.rsplit(['/', '\\']).next().unwrap_or_default().to_string();
    let Some(program) = args.first() else { return String::new() };
    let target = args.windows(2).find_map(|pair| {
        let (before, arg) = (pair[0].as_str(), pair[1].as_str());
        let after_flag = before.starts_with('-') && !["-m", "-y", "--yes"].contains(&before);
        let unsafe_shape = arg.starts_with('-')
            || arg.contains(char::is_whitespace)
            || arg.contains('=')
            || arg.contains("://");
        if after_flag || unsafe_shape {
            return None;
        }
        let lower = arg.to_lowercase();
        let wanted = before == "-m"
            || arg.starts_with('@')
            || SCRIPTS.iter().any(|e| lower.ends_with(e))
            || MARKERS.iter().any(|(m, _)| has_word(&lower, m));
        if !wanted {
            return None;
        }
        Some(if arg.starts_with('@') { arg.to_string() } else { file(arg) })
    });
    match target {
        Some(t) => redact(&format!("{} {t}", file(program))),
        None => file(program),
    }
}

/// Drops control and text-direction characters, so a process cannot rewrite the terminal.
fn clean(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .collect()
}

/// True if a flag or variable name suggests its value is a credential.
fn is_secret_name(s: &str) -> bool {
    const NAMES: &[&str] = &["key", "token", "secret", "passw", "pwd", "auth", "credential", "cookie"];
    let s = s.to_ascii_lowercase();
    NAMES.iter().any(|n| s.contains(n))
}

/// Like `redact`, but knows where each argument ends, so a value with spaces is hidden whole.
fn redact_args(args: &[String]) -> String {
    let mut hide_next = false;
    let safe: Vec<String> = args
        .iter()
        .map(|arg| {
            if std::mem::take(&mut hide_next) && !arg.starts_with('-') {
                return "***".into();
            }
            if arg.starts_with('-') {
                match arg.split_once('=') {
                    Some((name, _)) if is_secret_name(name) => return format!("{name}=***"),
                    None => hide_next = !arg.contains(char::is_whitespace) && is_secret_name(arg),
                    _ => {}
                }
            }
            arg.clone()
        })
        .collect();
    redact(&safe.join(" "))
}

/// Hides credentials before a command line is printed.
/// ponytail: recognises names and well-known prefixes only. A bare positional secret, or the
/// rest of a quoted value containing spaces, gets through.
fn redact(cmd: &str) -> String {
    const PREFIXES: &[&str] =
        &["sk-", "ghp_", "gho_", "ghs_", "github_pat_", "xoxb-", "xoxp-", "AKIA", "AIza", "eyJ", "glpat-"];
    // npm_ and hf_ also start ordinary names (npm_config_cache), so require a token-like tail.
    let token = |v: &str| {
        PREFIXES.iter().any(|p| v.starts_with(p))
            || ["npm_", "hf_"].iter().any(|p| {
                v.strip_prefix(p)
                    .is_some_and(|t| t.len() >= 30 && t.chars().all(|c| c.is_ascii_alphanumeric()))
            })
    };
    // user:password, but not a drive letter or a URL
    let login = |v: &str| {
        v.split_once(':')
            .is_some_and(|(user, pass)| user.len() > 1 && !pass.is_empty() && !pass.starts_with("//"))
    };
    let mut user_next = false;
    let mut hide_next = false;
    let words: Vec<String> = cmd
        .split_whitespace()
        .map(|word| {
            let bare = word.trim_matches(['"', '\'']);
            if std::mem::take(&mut user_next) && login(bare) {
                return "***".into();
            }
            if bare == "-u" || bare == "--user" {
                user_next = true;
                return word.to_string();
            }
            for flag in ["--user=", "-u"] {
                if bare.strip_prefix(flag).is_some_and(login) {
                    return format!("{flag}***");
                }
            }
            if bare.eq_ignore_ascii_case("bearer") || bare.eq_ignore_ascii_case("basic") {
                hide_next = true;
                return word.to_string();
            }
            if std::mem::take(&mut hide_next) && !bare.starts_with('-') {
                return "***".into();
            }
            if token(bare) {
                return "***".into();
            }
            if let Some((name, value)) = bare.split_once('=')
                && token(value)
            {
                return format!("{name}=***");
            }
            // user:password@ inside a URL
            let mut word = word.to_string();
            if let Some((scheme, rest)) = word.split_once("://")
                && let Some((user, host)) = rest.split_once('@')
                && !user.contains('/')
            {
                word = format!("{scheme}://***@{host}");
            }
            // NAME=value, --name=value, ?name=value
            for (i, _) in word.match_indices('=') {
                if is_secret_name(word[..i].rsplit(['?', '&', ';']).next().unwrap_or_default()) {
                    return format!("{}=***", &word[..i]);
                }
            }
            // name:value
            if let Some((name, value)) = word.split_once(':')
                && is_secret_name(name)
                && !value.is_empty()
                && !value.starts_with("//")
            {
                return format!("{name}:***");
            }
            // --token value, "Authorization: value"
            let bare = word.trim_matches(['"', '\'']);
            hide_next = (bare.starts_with('-') || bare.ends_with(':'))
                && !bare.contains('=')
                && is_secret_name(bare);
            word
        })
        .collect();
    words.join(" ")
}

/// The process and everything under it.
fn tree(root: u32, children: &HashMap<u32, Vec<u32>>) -> HashSet<u32> {
    let mut seen = HashSet::new();
    let mut stack = vec![root];
    while let Some(pid) = stack.pop() {
        if seen.insert(pid) {
            stack.extend(children.get(&pid).into_iter().flatten());
        }
    }
    seen
}

fn age(secs: u64) -> String {
    match secs {
        0..3600 => format!("{}m", secs / 60),
        3600..86400 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86400),
    }
}

const HELP: &str = "sobra: find dev processes left behind by a parent that no longer exists

USAGE:
    sobra [--full]                  list leftovers; closes nothing
    sobra stop [--full]             review leftovers and confirm each one
    sobra stop <PID>... [--yes]     stop only these leftovers

OPTIONS:
    --full       show whole command lines, with credentials redacted
    --yes        do not ask; needs explicit PIDs
    -h, --help
    -V, --version
";

#[derive(Debug, Default, PartialEq)]
struct Cli {
    stop: bool,
    pids: Vec<u32>,
    full: bool,
    yes: bool,
}

/// Strict on purpose: a typo must never turn into a different action.
fn parse(args: &[String]) -> Result<Cli, String> {
    let mut cli = Cli::default();
    for (i, arg) in args.iter().enumerate() {
        match arg.as_str() {
            "stop" if i == 0 => cli.stop = true,
            "--full" => cli.full = true,
            "--yes" => cli.yes = true,
            other => match other.parse() {
                Ok(pid) if cli.stop => cli.pids.push(pid),
                _ => return Err(format!("unknown argument: {}", clean(other))),
            },
        }
    }
    if cli.yes && cli.pids.is_empty() {
        return Err("--yes needs explicit PIDs: sobra stop <PID>... --yes".into());
    }
    Ok(cli)
}

struct Leftover {
    pid: u32,
    start: u64,
    /// The whole tree, root first.
    members: Vec<u32>,
    why: String,
    cwd: Option<String>,
    args: Vec<String>,
    memory: u64,
    age: u64,
    /// sobra itself runs inside this tree.
    hosts_sobra: bool,
}

/// The process and every parent above it.
fn ancestors(pid: u32, all: &HashMap<u32, Info>) -> HashSet<u32> {
    let mut seen = HashSet::new();
    let mut next = Some(pid);
    while let Some(pid) = next {
        if !seen.insert(pid) {
            break;
        }
        next = all.get(&pid).and_then(|p| p.parent);
    }
    seen
}

fn scan() -> Result<(System, Vec<Leftover>), String> {
    let mut sys = System::new().map_err(|e| format!("cannot read processes: {e:?}"))?;
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing()
            .with_memory()
            .with_user(UpdateKind::Always)
            .with_cmd(UpdateKind::Always)
            .with_cwd(UpdateKind::Always)
            .with_environ(UpdateKind::Always)
            .with_exe(UpdateKind::Always),
    );
    // Linux also reports threads as processes; skip them or memory is counted many times.
    let procs: HashMap<u32, &Process> = sys
        .processes()
        .iter()
        .filter(|(_, p)| p.thread_kind().is_none())
        .map(|(pid, p)| (pid.as_u32(), p))
        .collect();
    // Without our own user there is nothing safe to compare against.
    let Some(me) = procs.get(&std::process::id()).and_then(|p| p.user_id()) else {
        return Err("cannot determine the current user".into());
    };

    let all: HashMap<u32, Info> = procs
        .iter()
        .map(|(&pid, p)| {
            let args: Vec<String> =
                p.cmd().iter().map(|a| a.to_string_lossy().into_owned()).collect();
            // On Unix the reported name can be truncated or be a thread name, so prefer the file.
            let file = p.exe().and_then(|e| e.file_name()).filter(|_| !cfg!(windows));
            let info = Info {
                agent: agent_of(p.environ().iter().filter_map(|v| v.to_str())),
                parent: p.parent().map(Pid::as_u32),
                start: created(pid, p.start_time()),
                name: file.unwrap_or(p.name()).to_string_lossy().into_owned(),
                cmd: args.join(" "),
                args,
            };
            (pid, info)
        })
        .collect();

    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for (&pid, p) in &all {
        if let Some(parent) = p.parent
            && !is_orphan(p, &all)
        {
            children.entry(parent).or_default().push(pid);
        }
    }

    let jobs = launchd_jobs()?;
    let service = |pid: u32| {
        jobs.contains(&pid)
            || (cfg!(target_os = "linux")
                && is_systemd_service(pid, procs[&pid].environ().iter().filter_map(|v| v.to_str())))
    };
    let ours = ancestors(std::process::id(), &all);
    let mut found: Vec<Leftover> = all
        .iter()
        .filter(|&(&pid, p)| procs[&pid].user_id() == Some(me) && is_orphan(p, &all) && can_head(p) && !service(pid))
        .filter_map(|(&pid, p)| {
            // The leftover is often a shell wrapper, so look for the marker anywhere in its tree.
            let t = tree(pid, &children);
            let (why, matched) = why(t.iter().map(|id| &all[id]))?;
            let shown = *t.iter().filter(|id| all[id].cmd == matched.cmd).min()?;
            let mut members: Vec<u32> = t.into_iter().collect();
            members.sort_unstable_by_key(|&id| (id != pid, id));
            Some(Leftover {
                pid,
                start: p.start,
                why,
                cwd: procs[&pid].cwd().map(|c| c.to_string_lossy().into_owned()),
                args: all[&shown].args.clone(),
                memory: members.iter().map(|id| procs[id].memory()).sum(),
                age: procs[&pid].run_time(),
                hosts_sobra: members.iter().any(|id| ours.contains(id)),
                members,
            })
        })
        .collect();
    found.sort_unstable_by_key(|l| std::cmp::Reverse((l.memory, l.pid)));
    Ok((sys, found))
}

/// println! panics when the pipe is closed early (`| head`); just stop instead.
macro_rules! out {
    ($($t:tt)*) => {
        if writeln!(std::io::stdout(), $($t)*).is_err() {
            std::process::exit(0);
        }
    };
}

const BOLD: &str = "1";
const DIM: &str = "90";
const CYAN: &str = "36";
const GREEN: &str = "32";
const RED: &str = "31";
/// Width of the columns before the label, where the detail lines start.
const INDENT: &str = "                      ";

/// Color only on a terminal that understands it, and never with NO_COLOR.
fn color() -> bool {
    static COLOR: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *COLOR.get_or_init(|| std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none() && ansi())
}

/// The classic Windows console needs ANSI sequences switched on.
#[cfg(windows)]
fn ansi() -> bool {
    use std::ffi::c_void;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetStdHandle(handle: u32) -> *mut c_void;
        fn GetConsoleMode(console: *mut c_void, mode: *mut u32) -> i32;
        fn SetConsoleMode(console: *mut c_void, mode: u32) -> i32;
    }
    const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
    const VIRTUAL_TERMINAL: u32 = 0x0004;
    // SAFETY: plain Win32 calls on our own stdout handle, with a valid pointer for the mode.
    unsafe {
        let console = GetStdHandle(STD_OUTPUT_HANDLE);
        let mut mode = 0;
        GetConsoleMode(console, &mut mode) != 0 && SetConsoleMode(console, mode | VIRTUAL_TERMINAL) != 0
    }
}

#[cfg(not(windows))]
fn ansi() -> bool {
    true
}

fn paint(style: &str, text: &str) -> String {
    if color() { format!("\x1b[{style}m{text}\x1b[0m") } else { text.to_string() }
}

fn plural(n: usize, word: &str) -> String {
    let ending = if n == 1 { "" } else if word.ends_with('s') { "es" } else { "s" };
    format!("{n} {word}{ending}")
}

/// One leftover: its numbers and what it is, then the command and the folder underneath.
fn show(l: &Leftover, full: bool) {
    let memory = format!("{} MB", l.memory / 1_048_576);
    out!("{}  {memory:>7}  {:>3}  {}", paint(BOLD, &format!("{:>7}", l.pid)), age(l.age), paint(CYAN, &l.why));
    let cmd = if full { redact_args(&l.args) } else { summary(&l.args) };
    out!("{INDENT}{}", clean(&cmd).chars().take(140).collect::<String>());
    if let Some(cwd) = &l.cwd {
        out!("{INDENT}{}", paint(DIM, &clean(cwd)));
    }
}

fn confirmed(question: &str) -> bool {
    print!("{question} [y/N] ");
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    // End of input or a read error counts as no.
    std::io::stdin().read_line(&mut answer).is_ok()
        && matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// Stops one leftover after checking it again. Returns how many processes are still running.
fn stop(target: &Leftover) -> Result<usize, String> {
    // The user may have taken a while to answer: never act on the old list.
    let (sys, found) = scan()?;
    let now = found
        .iter()
        .find(|l| l.pid == target.pid && l.start == target.start && !l.hosts_sobra)
        .ok_or("it changed since it was listed; left alone")?;
    let members: Vec<(Pid, u64)> = now
        .members
        .iter()
        .filter_map(|&id| sys.process(Pid::from_u32(id)).map(|p| (p.pid(), p.start_time())))
        .collect();
    let running = || -> Result<Vec<(Pid, u64)>, String> {
        let mut now = System::new().map_err(|e| format!("cannot read processes: {e:?}"))?;
        now.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
        Ok(members
            .iter()
            .copied()
            .filter(|(pid, start)| now.process(*pid).is_some_and(|p| p.start_time() == *start))
            .collect())
    };
    // Root first, so it cannot start replacements. SIGTERM on Unix; Windows has no equivalent
    // for console processes, so it is forced there.
    for (pid, _) in &members {
        if let Some(p) = sys.process(*pid)
            && p.kill_with(Signal::Term).is_none()
        {
            p.kill();
        }
    }
    let mut alive = members.clone();
    for _ in 0..10 {
        std::thread::sleep(std::time::Duration::from_millis(300));
        alive = running()?;
        if alive.is_empty() {
            return Ok(0);
        }
    }
    // Whatever ignored the request is forced.
    for (pid, _) in &alive {
        if let Some(p) = sys.process(*pid) {
            p.kill();
        }
    }
    std::thread::sleep(std::time::Duration::from_millis(500));
    Ok(running()?.len())
}

fn run(cli: &Cli) -> Result<bool, String> {
    let (_, found) = scan()?;
    let mut ok = true;
    for pid in &cli.pids {
        if !found.iter().any(|l| l.pid == *pid) {
            eprintln!("sobra: pid {pid} is not a leftover; left alone");
            ok = false;
        }
    }
    let selected: Vec<&Leftover> =
        found.iter().filter(|l| cli.pids.is_empty() || cli.pids.contains(&l.pid)).collect();
    if selected.is_empty() {
        if cli.pids.is_empty() {
            out!("No leftovers found.");
        }
        return Ok(ok);
    }
    let total: u64 = selected.iter().map(|l| l.memory).sum();
    let headline = format!("{} using {} MB", plural(selected.len(), "leftover"), total / 1_048_576);
    out!("{}\n", paint(BOLD, &headline));
    out!("{}", paint(DIM, "    PID   MEMORY  AGE  WHAT"));
    let mut stopped = 0;
    for l in &selected {
        show(l, cli.full);
        if !cli.stop {
            if !std::ptr::eq(*l, *selected.last().unwrap_or(l)) {
                out!("");
            }
            continue;
        }
        if l.hosts_sobra {
            out!("{INDENT}skipped: sobra is running inside this process tree");
            ok &= !cli.pids.contains(&l.pid);
        } else if cli.yes || confirmed(&format!("{INDENT}Stop it ({})?", plural(l.members.len(), "process"))) {
            match stop(l) {
                Ok(0) => {
                    stopped += 1;
                    out!("{INDENT}{}", paint(GREEN, "stopped"));
                }
                Ok(alive) => {
                    out!("{INDENT}{}", paint(RED, &format!("still running: {}", plural(alive, "process"))));
                    ok = false;
                }
                Err(e) => {
                    out!("{INDENT}{}", paint(RED, &e));
                    ok = false;
                }
            }
        } else {
            out!("{INDENT}kept");
        }
        out!("");
    }
    if cli.stop {
        out!("Stopped {stopped} of {}.", selected.len());
    } else {
        out!("\nNothing was closed. To stop them: sobra stop");
    }
    Ok(ok)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        let _ = write!(std::io::stdout(), "{HELP}");
        return ExitCode::SUCCESS;
    }
    if args.iter().any(|a| a == "-V" || a == "--version") {
        out!("sobra {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    let cli = match parse(&args) {
        Ok(cli) => cli,
        Err(e) => {
            eprintln!("sobra: {e}\n\n{HELP}");
            return ExitCode::from(2);
        }
    };
    match run(&cli) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("sobra: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(parent: Option<u32>, start: u64) -> Info {
        Info { parent, start, ..proc("node", "") }
    }

    #[test]
    fn orphan_when_parent_is_gone_or_pid_was_reused() {
        let all = HashMap::from([(10, info(Some(2), 100)), (20, info(Some(2), 500))]);
        assert!(is_orphan(&info(Some(99), 200), &all), "missing parent");
        assert!(is_orphan(&info(Some(20), 200), &all), "reused pid");
        assert!(!is_orphan(&info(Some(10), 200), &all), "live parent");
    }

    fn proc(name: &str, cmd: &str) -> Info {
        let args = cmd.split_whitespace().map(String::from).collect();
        Info { parent: None, start: 0, name: name.into(), cmd: cmd.into(), args, agent: None }
    }

    fn label(name: &str, cmd: &str) -> Option<String> {
        why(std::iter::once(&proc(name, cmd))).map(|w| w.0)
    }

    #[test]
    fn labels_only_dev_processes_with_a_marker() {
        assert_eq!(label("node.exe", r"node C:\x\mcp-server.js"), Some("MCP server".into()));
        assert_eq!(label("chrome.exe", "chrome --headless=new"), Some("headless browser".into()));
        assert_eq!(label("node.exe", "node build.js"), None);
        assert_eq!(label("explorer.exe", "explorer mcp"), None);
        assert_eq!(label("chrome.exe", "chrome https://vite.dev"), None);
    }

    #[test]
    fn markers_match_whole_words_only() {
        assert_eq!(label("node", "node node_modules/vite/bin/vite.js"), Some("dev server".into()));
        assert_eq!(label("node", "npx chrome-devtools-mcp@latest"), Some("MCP server".into()));
        assert_eq!(label("python", "python -m mcp_server_git"), Some("MCP server".into()));
        assert_eq!(label("node", "node vitest run"), None);
        assert_eq!(label("node", "node invite.js"), None);
    }

    #[test]
    fn tree_label_does_not_depend_on_order() {
        let procs = [proc("node", "node vite"), proc("node", "node mcp.js")];
        assert_eq!(why(procs.iter()).map(|w| w.0), Some("MCP server".into()));
        assert_eq!(why(procs.iter().rev()).map(|w| w.0), Some("MCP server".into()));
    }

    #[test]
    fn redacts_credentials_and_keeps_the_rest() {
        for cmd in [
            "node s.js --api-key=S3CRET",
            "node s.js --token S3CRET",
            "cmd /c set GITHUB_TOKEN=S3CRET",
            "curl -H \"Authorization: Bearer S3CRET\"",
            "curl -H \"X-Api-Key: S3CRET\"",
            "curl -H X-Api-Key:S3CRET",
            "node s.js postgres://bob:S3CRET@localhost/db",
            "node s.js https://x.test/mcp?v=1&access_token=S3CRET",
            "node s.js sk-S3CRET",
            "curl -u bob:S3CRET https://x.test",
            "curl -ubob:S3CRET",
            "curl --user=bob:S3CRET",
            "git push glpat-S3CRET",
            "x hf_S3CRETabcdefghijklmnopqrstuvwxyz",
            "x T=npm_S3CRETabcdefghijklmnopqrstuvwxyz",
        ] {
            let out = redact(cmd);
            assert!(!out.contains("S3CRET") && out.contains("***"), "{cmd} -> {out}");
        }
        let plain = r"node C:\x\mcp-server.js --port 3000 https://x.test/a";
        assert_eq!(redact(plain), plain);
        assert_eq!(redact("s --no-auth --port 1"), "s --no-auth --port 1");
        for cmd in ["python -u app.py", r"python -u C:\x\app.py", "x npm_config_cache=/tmp hf_hub"] {
            assert_eq!(redact(cmd), cmd);
        }
    }

    #[test]
    fn summary_shows_the_target_and_no_other_argument() {
        let short = |cmd: &str| summary(&proc("node", cmd).args);
        assert_eq!(short("/usr/bin/node /a/mcp-server.js -u bob:S3CRET"), "node mcp-server.js");
        assert_eq!(short("python -m http.server 8000"), "python http.server");
        assert_eq!(short("npx -y @scope/server-x glpat-S3CRET"), "npx @scope/server-x");
        assert_eq!(short("node -e S3CRET.js"), "node");
        assert_eq!(short("tool --password S3CRET-mcp"), "tool");
        assert_eq!(summary(&["cmd".into(), "set X=S3CRET && a.js".into()]), "cmd");
        assert_eq!(summary(&[]), "");
    }

    #[test]
    fn clean_removes_terminal_escapes() {
        assert_eq!(clean("a\x1b[2Jb\r\n\u{202e}c"), "a[2Jbc");
    }

    #[test]
    fn recognises_every_python_name() {
        for name in ["python.exe", "pythonw.exe", "python3", "python3.14", "python3.14t.exe"] {
            assert_eq!(label(name, "x mcp"), Some("MCP server".into()), "{name}");
        }
        assert_eq!(label("pythonic.exe", "x mcp"), None);
    }

    #[test]
    fn hides_a_whole_argument_with_spaces() {
        let args = |a: &[&str]| redact_args(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(args(&["t", "--password", "two words"]), "t --password ***");
        assert_eq!(args(&["t", "--password=two words"]), "t --password=***");
        assert_eq!(args(&["t", "--no-auth", "--port", "1"]), "t --no-auth --port 1");
    }

    #[test]
    fn parses_strictly() {
        let cli = |a: &[&str]| parse(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(cli(&[]), Ok(Cli::default()));
        assert_eq!(cli(&["stop", "12", "--yes"]).map(|c| (c.stop, c.pids, c.yes)), Ok((true, vec![12], true)));
        for bad in [&["--yes"][..], &["stop", "--yes"], &["12"], &["--full", "stop"], &["stpo"], &["stop", "-1"]] {
            assert!(cli(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn ancestors_reach_the_root_and_survive_cycles() {
        let all = HashMap::from([(1, info(Some(3), 0)), (2, info(Some(1), 0)), (3, info(Some(2), 0))]);
        assert_eq!(ancestors(3, &all), HashSet::from([1, 2, 3]));
    }

    #[test]
    fn shows_the_server_rather_than_the_shell_around_it() {
        let mut shell = proc("bash", "bash -c 'python -m http.server'");
        shell.args = vec!["bash".into(), "-c".into(), "python -m http.server".into()];
        let server = proc("python", "python -m http.server");
        let tree = [shell, server];
        assert_eq!(why(tree.iter()).map(|w| w.1.name.as_str()), Some("python"));
    }

    #[cfg(windows)]
    #[test]
    fn creation_times_separate_processes_started_in_the_same_second() {
        let spawn = || std::process::Command::new("cmd").args(["/c", "exit"]).spawn().unwrap();
        // The handles held by `Child` keep both readable after they exit.
        let (mut first, mut second) = (spawn(), spawn());
        assert!(created(first.id(), 0) < created(second.id(), 0));
        first.wait().unwrap();
        second.wait().unwrap();
    }

    #[test]
    fn names_the_agent_from_its_environment() {
        let tagged = |name: &str, cmd: &str, var: &str| {
            let info = Info { agent: agent_of([var].into_iter()), ..proc(name, cmd) };
            why(std::iter::once(&info)).map(|w| w.0)
        };
        for (var, agent) in AGENT_ENV {
            assert_eq!(tagged("node", "node s.js", &format!("{var}=1")), Some(agent.to_string()));
        }
        assert_eq!(tagged("node", "node vite", "CODEX_THREAD_ID=x"), Some("dev server (Codex)".into()));
        assert_eq!(tagged("notepad.exe", "notepad", "CLAUDECODE=1"), None, "not a dev process");
        assert_eq!(tagged("node", "node s.js", "PATH=/x/CLAUDECODE"), None);
    }

    #[test]
    fn knows_the_other_agents_by_command_line() {
        for (cmd, agent) in [
            ("node /n/@openai/codex/bin/codex.js", "Codex"),
            ("node /n/@google/gemini-cli/index.js", "Gemini CLI"),
            ("node /home/u/.cursor/x.js", "Cursor"),
            ("node /n/@github/copilot/index.js", "Copilot CLI"),
            ("node /home/u/.config/opencode/x.js", "OpenCode"),
            ("python -m aider", "Aider"),
            ("node /home/u/.codeium/x.js", "Windsurf"),
        ] {
            let name = cmd.split(' ').next().unwrap();
            assert_eq!(label(name, cmd), Some(agent.into()), "{cmd}");
        }
    }

    #[test]
    fn system_services_are_recognised() {
        assert!(is_systemd_service(7, ["SYSTEMD_EXEC_PID=7"].into_iter()));
        assert!(!is_systemd_service(8, ["SYSTEMD_EXEC_PID=7"].into_iter()), "only inherited");
        let list = "PID\tStatus\tLabel\n41\t0\tcom.x.server\n-\t0\tcom.x.idle\n42\t0\tapplication.com.x.Term\n";
        assert_eq!(job_pids(list), HashSet::from([41]));
    }

    #[test]
    fn applications_never_head_a_leftover_tree() {
        for name in ["explorer.exe", "Code.exe", "WindowsTerminal.exe", "claude.exe"] {
            assert!(!can_head(&proc(name, name)), "{name}");
        }
        assert!(!can_head(&proc("chrome.exe", "chrome")));
        assert!(can_head(&proc("chrome.exe", "chrome --headless")));
        assert!(can_head(&proc("bash.exe", "bash -c x")));
    }

    #[test]
    fn tree_includes_descendants_and_survives_cycles() {
        let children = HashMap::from([(1, vec![2]), (2, vec![3, 1])]);
        assert_eq!(tree(1, &children), HashSet::from([1, 2, 3]));
    }
}
