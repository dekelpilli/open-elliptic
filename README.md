# OpenElliptic

Clojure editing for [OpenIDEA](https://openidea.sh), on top of its built-in Clojure language
and clojure-lsp (completion, navigation, find usages, rename, clj-kondo diagnostics,
formatting, refactoring code actions such as thread/unthread and clean ns).

This plugin adds:

- **Highlighting**: strings, comments, numbers, keywords, regexes, chars, and `#_` forms shown as comments.
- **Structural editing** (`Clojure › Structural Editing` in Find Action): slurp/barf, splice,
  raise, splice killing forwards/backwards, kill (to the end of the line, keeping forms whole),
  kill sexp and copy as kill (to the clipboard), wrap with `()` `[]` `{}` `""`, split, join, move forward/backward, into and out of
  forms in either direction, close and newline, move form up/down.
- **Extend / Shrink Selection** (`Ctrl+W` / `Ctrl+Shift+W`): selects the form at the caret, then
  the enclosing list's contents, then the whole list, and so on outwards. For ⌥↑ / ⌥↓, see
  [MANUAL_STEPS.md](MANUAL_STEPS.md).
- **REPL**: `Clojure: Start REPL` starts an nREPL server on a Unix socket in
  `~/.cache/open-elliptic/` (`lein` or `clojure`, adding nREPL 1.8.0), shown in a terminal tab.
  Send the top form or the form before the caret, load the editor's text, switch namespace or
  run the namespace's tests; the value is shown as a message, and the evaluation in the
  `Clojure REPL` tool window, a console that evaluates what you type (Enter sends, Shift+Enter
  adds a line, ↑/↓ go through history, Ctrl+L clears). Cancelling the evaluation's progress task interrupts it. Babashka falls back to
  typing into a `bb repl` terminal.
- **REPL run configurations**: `Clojure REPL › Local` and `Clojure REPL › Remote` in Run › Edit
  Configurations. Local starts the same nREPL server in the Run tool window, with optional aliases
  (Clojure CLI) or profiles (Leiningen). Remote connects to a running nREPL server at a host and port
  (by default from `.nrepl-port`) through a small JVM proxy, since plugins can't open TCP sockets.
  Only one REPL per project is connected at a time.
- **Run targets**: `lein test`, `lein run`, `clojure -X:test`.

## Install

CI builds an `open-elliptic.clojure-<version>.oiplugin` package on every push.

1. Download it:
   - a release: the `.oiplugin` asset on the [Releases](https://github.com/dekelpilli/open-elliptic/releases) page
     (published for each `v*` tag), or
   - the latest build: open a successful run of the
     [Build workflow](https://github.com/dekelpilli/open-elliptic/actions/workflows/build.yaml), download the
     `open-elliptic` artifact and unzip it to get the `.oiplugin`.
2. In OpenIDEA: Settings › Plugins › gear menu › **Install Plugin from Package File…**, and pick the `.oiplugin`.
3. Grant the permissions it asks for. The package is signed by publisher `open-elliptic`; OpenIDEA
   doesn't know that publisher unless it's in a marketplace index you use, so the dialog may still
   say it isn't from a trusted publisher.

Then see [MANUAL_STEPS.md](MANUAL_STEPS.md) for the settings the plugin can't make itself.

## Build and run

```sh
export PATH="$HOME/.cargo/bin:$PATH"     # rustup's cargo, not Homebrew's
rustup target add wasm32-wasip2
cargo test
openidea-plugin build                    # or: cargo build --release --target wasm32-wasip2 && cp target/wasm32-wasip2/release/open_elliptic.wasm dist/plugin.wasm
openidea-plugin link
```

Then in OpenIDEA: Settings › Plugins › Review Permissions › Allow.
