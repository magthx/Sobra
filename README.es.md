# sobra

[English](README.md) | Español | [简体中文](README.zh-CN.md)

[![ci](https://github.com/magthx/Sobra/actions/workflows/ci.yml/badge.svg)](https://github.com/magthx/Sobra/actions/workflows/ci.yml) [![license: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

Encuentra los procesos de desarrollo que sobrevivieron a quien los inició (servidores MCP, servidores de desarrollo, navegadores headless, shells de agentes) y detiene los que tú elijas. Funciona en Windows, Linux y macOS.

![sobra muestra dos procesos abandonados y los detiene](assets/demo.gif)

## Instalación

Descarga el archivo para tu sistema desde la [última versión](https://github.com/magthx/Sobra/releases/latest), extráelo y ejecuta `sobra`.

| Sistema | Archivo |
|---|---|
| Windows x64 | `sobra-x86_64-pc-windows-msvc.zip` |
| Linux x64 | `sobra-x86_64-unknown-linux-musl.tar.gz` |
| macOS, Apple silicon | `sobra-aarch64-apple-darwin.tar.gz` |
| macOS, Intel | `sobra-x86_64-apple-darwin.tar.gz` |

`SHA256SUMS`, en la versión publicada, lista la suma de verificación de cada archivo. Los binarios no están firmados: Windows SmartScreen puede avisarte, y en macOS quizá necesites `xattr -d com.apple.quarantine sobra`.

O compílalo con [Rust](https://rustup.rs):

```
cargo install --git https://github.com/magthx/Sobra --locked
```

## Uso

```
sobra                        lista los sobrantes; no cierra nada
sobra stop                   revisa los sobrantes y confirma cada uno
sobra stop <PID>...          detiene solo estos, con confirmación
sobra stop <PID>... --yes    detiene solo estos, sin preguntar
sobra --full                 muestra las líneas de comando completas, con las credenciales ocultas
```

```
    PID   MEMORY  AGE  WHAT
   6036   125 MB   3h  dev server
                      cmd.exe vite.cmd
                      C:\work\shop
```

Código de salida: 0 si todo salió bien, 1 si algo no se pudo hacer, 2 si los argumentos son incorrectos.

## Agentes

Un sobrante se atribuye a un agente de dos formas: por una variable de entorno que el agente define en lo que lanza, y por nombres en la línea de comandos.

| Agente | Variable | Línea de comandos |
|---|---|---|
| Claude Code | `CLAUDECODE` | `.claude`, `claude-code` |
| Codex | `CODEX_THREAD_ID`, `CODEX_SANDBOX` | `.codex`, `@openai/codex` |
| Gemini CLI | `GEMINI_CLI` | `.gemini`, `gemini-cli` |
| Cursor | `CURSOR_AGENT` | `.cursor`, `cursor-agent` |
| Copilot CLI | `COPILOT_CLI` | `.copilot`, `@github/copilot` |
| OpenCode | `OPENCODE` | `opencode` |
| Aider | | `aider` |
| Windsurf | | `.codeium` |

Solo Claude Code se ha probado con una sesión real. Las demás filas se basan en la documentación de cada herramienta o en reportes de la comunidad, y en procesos simulados; los nombres de las variables pueden cambiar entre versiones. Solo se leen los nombres de las variables, nunca sus valores.

Como estas variables se heredan, todo lo que inicies desde un shell que abrió un agente se atribuye también a ese agente.

## Seguridad

- Listar nunca cierra nada.
- `stop` pregunta por cada árbol de procesos; cualquier respuesta distinta de `y` o `yes` lo conserva.
- `--yes` solo funciona con PIDs explícitos, así que no hay un interruptor de "detener todo".
- Justo antes de detener, la lista se vuelve a leer. Un proceso que cambió o que obtuvo un padre se deja en paz.
- El árbol en el que se está ejecutando sobra nunca se detiene.
- Aplicaciones como `explorer.exe`, terminales y editores nunca se listan como sobrantes.
- Solo se consideran los procesos de tu propio usuario. No se necesitan permisos de administrador.
- Los argumentos se ocultan por defecto; los caracteres de control se eliminan de la salida.

**En Windows la detención es forzada** (`taskkill /F`): se pierde el estado sin guardar. En Linux y macOS los procesos reciben primero `SIGTERM` y solo se fuerzan si siguen vivos.

Los servicios del sistema (systemd, launchd) no se tratan como sobrantes.

## Limitaciones

- Solo un proceso de desarrollo o un navegador headless puede encabezar un sobrante. Una aplicación o un binario de agente huérfano no se lista, ni lo que siga ejecutándose debajo.
- "Huérfano" significa que el padre ya no existe. Un servidor que separaste a propósito también aparece, igual que una terminal cuyo lanzador se cerró o reinició. Lee antes de confirmar.
- No se puede saber qué sesión de agente inició un proceso después de que el padre desaparece.
- La detección se basa en el nombre del programa, la línea de comandos y las variables del agente, así que habrá omisiones y falsos positivos.
- La ocultación de `--full` hace lo que puede: `-p password` y los secretos sueltos se escapan. Revisa la salida antes de compartirla.
- Se probó con una sesión de Claude Code cerrada a la fuerza en Windows: su servidor MCP stdio terminó con ella, mientras que el servidor web en segundo plano y el comando de shell en ejecución quedaron vivos y se encontraron. No se han probado otros agentes.
- Linux y macOS están cubiertos por pruebas automáticas en los runners de GitHub, no por uso diario. Un systemd anterior a la versión 248 no marca sus servicios, así que lee antes de confirmar.

## Pruebas

```
cargo test
cargo build --release
python tests/battery.py      # Windows
python3 tests/unix.py        # Linux, macOS
```

Ambas inician procesos reales, ejecutan sobra contra ellos y los detienen; necesitan Python y Node.

## Licencia

MIT
