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
  run the namespace's tests; output goes to the `Clojure REPL` output channel and the value is
  shown as a message. Cancelling the evaluation's progress task interrupts it. Babashka falls back to
  typing into a `bb repl` terminal.
- **Run targets**: `lein test`, `lein run`, `clojure -X:test`.

## Build and run

```sh
export PATH="$HOME/.cargo/bin:$PATH"     # rustup's cargo, not Homebrew's
rustup target add wasm32-wasip2
cargo test
openidea-plugin build                    # or: cargo build --release --target wasm32-wasip2 && cp target/wasm32-wasip2/release/open_elliptic.wasm dist/plugin.wasm
openidea-plugin link
```

Then in OpenIDEA: Settings › Plugins › Review Permissions › Allow.
