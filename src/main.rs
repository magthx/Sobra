//! sobra: lists dev processes left behind by a parent that no longer exists. Never kills anything.

use std::collections::{HashMap, HashSet};
use sysinfo::{Pid, Process, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

/// Runtimes and tools that agents tend to launch.
const DEV_NAMES: &[&str] = &[
    "node", "bun", "deno", "uv", "uvx", "npm", "npx", "pnpm",
    "esbuild", "bash", "sh", "zsh", "pwsh", "powershell", "cmd",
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
];

struct Info {
    parent: Option<u32>,
    start: u64,
    name: String,
    cmd: String,
    args: Vec<String>,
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

/// Position in MARKERS of the best reason this process looks like a leftover.
fn rank(name: &str, cmd: &str) -> Option<usize> {
    let name = name.to_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    let cmd = cmd.to_lowercase().replace('\\', "/");
    // A headless browser is recognised by its flag, whatever the binary is called.
    let browser = ["chrome", "chromium", "msedge"].contains(&name) && has_word(&cmd, "--headless");
    if !browser && !is_dev(name) {
        return None;
    }
    MARKERS.iter().position(|(m, _)| has_word(&cmd, m))
}

/// Label for a whole process tree, and the process that earned it.
/// Independent of the order the processes come in.
fn why<'a>(tree: impl Iterator<Item = &'a Info>) -> Option<(&'static str, &'a Info)> {
    tree.filter_map(|p| Some((rank(&p.name, &p.cmd)?, p)))
        .min_by_key(|&(i, p)| (i, &p.cmd))
        .map(|(i, p)| (MARKERS[i].1, p))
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

fn main() {
    let full = std::env::args().any(|a| a == "--full");
    let mut sys = System::new().expect("sysinfo");
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing()
            .with_memory()
            .with_user(UpdateKind::Always)
            .with_cmd(UpdateKind::Always)
            .with_cwd(UpdateKind::Always),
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
        eprintln!("sobra: cannot determine the current user; nothing listed.");
        std::process::exit(1);
    };

    let all: HashMap<u32, Info> = procs
        .iter()
        .map(|(&pid, p)| {
            let args: Vec<String> =
                p.cmd().iter().map(|a| a.to_string_lossy().into_owned()).collect();
            let info = Info {
                parent: p.parent().map(Pid::as_u32),
                start: p.start_time(),
                name: p.name().to_string_lossy().into_owned(),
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

    let mut found: Vec<(u64, u32, usize, &str, u32)> = all
        .iter()
        .filter(|(pid, p)| procs[pid].user_id() == Some(me) && is_orphan(p, &all))
        .filter_map(|(&pid, _)| {
            // The leftover is often a shell wrapper, so look for the marker anywhere in its tree.
            let t = tree(pid, &children);
            let (why, matched) = why(t.iter().map(|id| &all[id]))?;
            let shown = *t.iter().filter(|id| all[id].cmd == matched.cmd).min()?;
            let mem = t.iter().map(|id| procs[id].memory()).sum();
            Some((mem, pid, t.len(), why, shown))
        })
        .collect();
    found.sort_unstable_by(|a, b| b.cmp(a));

    if found.is_empty() {
        println!("No leftovers found.");
        return;
    }
    for &(mem, pid, count, why, shown) in &found {
        let p = procs[&pid];
        println!(
            "{:>6} MB  {:>4}  pid {pid}  {} ({count} proc)  {why}",
            mem / 1_048_576,
            age(p.run_time()),
            clean(&all[&pid].name),
        );
        if let Some(cwd) = p.cwd() {
            println!("           in  {}", clean(&cwd.to_string_lossy()));
        }
        let cmd = if full { redact_args(&all[&shown].args) } else { summary(&all[&shown].args) };
        println!("           cmd {}", clean(&cmd).chars().take(140).collect::<String>());
    }
    let total: u64 = found.iter().map(|f| f.0).sum();
    println!("\n{} leftovers, {} MB. Nothing was closed.", found.len(), total / 1_048_576);
    if !full {
        println!("Arguments are hidden; use --full to see them.");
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
        Info { parent: None, start: 0, name: name.into(), cmd: cmd.into(), args }
    }

    fn label(name: &str, cmd: &str) -> Option<&'static str> {
        why(std::iter::once(&proc(name, cmd))).map(|w| w.0)
    }

    #[test]
    fn labels_only_dev_processes_with_a_marker() {
        assert_eq!(label("node.exe", r"node C:\x\mcp-server.js"), Some("MCP server"));
        assert_eq!(label("chrome.exe", "chrome --headless=new"), Some("headless browser"));
        assert_eq!(label("node.exe", "node build.js"), None);
        assert_eq!(label("explorer.exe", "explorer mcp"), None);
        assert_eq!(label("chrome.exe", "chrome https://vite.dev"), None);
    }

    #[test]
    fn markers_match_whole_words_only() {
        assert_eq!(label("node", "node node_modules/vite/bin/vite.js"), Some("dev server"));
        assert_eq!(label("node", "npx chrome-devtools-mcp@latest"), Some("MCP server"));
        assert_eq!(label("python", "python -m mcp_server_git"), Some("MCP server"));
        assert_eq!(label("node", "node vitest run"), None);
        assert_eq!(label("node", "node invite.js"), None);
    }

    #[test]
    fn tree_label_does_not_depend_on_order() {
        let procs = [proc("node", "node vite"), proc("node", "node mcp.js")];
        assert_eq!(why(procs.iter()).map(|w| w.0), Some("MCP server"));
        assert_eq!(why(procs.iter().rev()).map(|w| w.0), Some("MCP server"));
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
            assert_eq!(label(name, "x mcp"), Some("MCP server"), "{name}");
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
    fn tree_includes_descendants_and_survives_cycles() {
        let children = HashMap::from([(1, vec![2]), (2, vec![3, 1])]);
        assert_eq!(tree(1, &children), HashSet::from([1, 2, 3]));
    }
}
