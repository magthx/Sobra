# sobra

[English](README.md) | [Español](README.es.md) | 简体中文

[![ci](https://github.com/magthx/Sobra/actions/workflows/ci.yml/badge.svg)](https://github.com/magthx/Sobra/actions/workflows/ci.yml) [![license: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

找出在启动者退出后仍然存活的开发进程（MCP 服务器、开发服务器、无头浏览器、智能体的 shell），并停止你选中的进程。支持 Windows、Linux 和 macOS。

![sobra 列出两个残留进程并停止它们](assets/demo.gif)

## 安装

从[最新版本](https://github.com/magthx/Sobra/releases/latest)下载适用于你系统的压缩包，解压后运行 `sobra`。

| 系统 | 压缩包 |
|---|---|
| Windows x64 | `sobra-x86_64-pc-windows-msvc.zip` |
| Linux x64 | `sobra-x86_64-unknown-linux-musl.tar.gz` |
| macOS，Apple 芯片 | `sobra-aarch64-apple-darwin.tar.gz` |
| macOS，Intel | `sobra-x86_64-apple-darwin.tar.gz` |

版本中的 `SHA256SUMS` 列出了每个压缩包的校验和。二进制文件未经代码签名：Windows SmartScreen 可能会发出警告，在 macOS 上可能需要执行 `xattr -d com.apple.quarantine sobra`。

也可以用 [Rust](https://rustup.rs) 自行编译：

```
cargo install --git https://github.com/magthx/Sobra --locked
```

## 使用

```
sobra                        列出残留进程；不关闭任何东西
sobra stop                   逐个检查并确认残留进程
sobra stop <PID>...          只停止这些进程，需要确认
sobra stop <PID>... --yes    只停止这些进程，不再询问
sobra --full                 显示完整命令行，凭据会被隐藏
```

```
    PID   MEMORY  AGE  WHAT
   6036   125 MB   3h  dev server
                      cmd.exe vite.cmd
                      C:\work\shop
```

退出码：0 表示成功，1 表示某项操作无法完成，2 表示参数错误。

## 智能体

残留进程通过两种方式归属到某个智能体：智能体为其启动的程序设置的环境变量，以及命令行中的名称。

| 智能体 | 环境变量 | 命令行 |
|---|---|---|
| Claude Code | `CLAUDECODE` | `.claude`, `claude-code` |
| Codex | `CODEX_THREAD_ID`, `CODEX_SANDBOX` | `.codex`, `@openai/codex` |
| Gemini CLI | `GEMINI_CLI` | `.gemini`, `gemini-cli` |
| Cursor | `CURSOR_AGENT` | `.cursor`, `cursor-agent` |
| Copilot CLI | `COPILOT_CLI` | `.copilot`, `@github/copilot` |
| OpenCode | `OPENCODE` | `opencode` |
| Aider | | `aider` |
| Windsurf | | `.codeium` |

只有 Claude Code 在真实会话中测试过。其他各行依据的是各工具的文档或社区反馈以及模拟进程；变量名可能随版本而变化。程序只读取变量名，从不读取变量值。

由于这些变量会被继承，从智能体打开的 shell 中启动的任何程序也会归属到该智能体。

## 安全性

- 列出操作绝不关闭任何进程。
- `stop` 会逐个询问每棵进程树；除 `y` 或 `yes` 以外的回答都会保留它。
- `--yes` 只能与明确指定的 PID 一起使用，因此不存在“全部停止”的开关。
- 停止前会重新读取列表。发生变化或有了父进程的进程会被放过。
- sobra 自身所在的进程树永远不会被停止。
- `explorer.exe`、终端和编辑器等应用程序永远不会被列为残留进程。
- 只处理当前用户的进程，不需要管理员权限。
- 参数默认隐藏；输出中的控制字符会被移除。

**在 Windows 上是强制停止**（`taskkill /F`）：未保存的状态会丢失。在 Linux 和 macOS 上，进程会先收到 `SIGTERM`，仅当它们仍然存活时才强制结束。

系统服务（systemd、launchd）不会被视为残留进程。

## 局限

- 只有开发进程或无头浏览器可以作为残留进程树的根。孤立的应用程序或智能体二进制文件不会被列出，其下仍在运行的进程也不会。
- “孤立”指父进程已不存在。你有意分离运行的服务器也会出现，启动器已关闭或重启的终端同样可能出现。确认前请仔细阅读。
- 父进程消失后，无法再得知是哪个智能体会话启动了某个进程。
- 匹配依据是程序名、命令行和智能体变量，因此可能有遗漏和误报。
- `--full` 的隐藏功能只是尽力而为：`-p password` 和单独出现的密钥仍会显示。分享输出前请先检查。
- 在 Windows 上用强制关闭的 Claude Code 会话测试过：它的 stdio MCP 服务器随之退出，而后台 Web 服务器和正在运行的 shell 命令残留下来并被找到。其他智能体尚未测试。
- Linux 和 macOS 由 GitHub 运行器上的自动化测试覆盖，而非日常使用。版本低于 248 的 systemd 不会标记其服务，因此确认前请仔细阅读。

## 测试

```
cargo test
cargo build --release
python tests/battery.py      # Windows
python3 tests/unix.py        # Linux, macOS
```

两者都会启动真实进程，用 sobra 检测并停止它们；需要 Python 和 Node。

## 许可证

MIT
