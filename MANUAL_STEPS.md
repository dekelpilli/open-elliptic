# Manual steps

Settings the plugin can't make for you.

## ⌥↑ / ⌥↓ for Extend / Shrink Selection

The plugin binds `Clojure: Extend Selection` / `Clojure: Shrink Selection` to `Ctrl+W` /
`Ctrl+Shift+W`. The IDE drops a plugin's shortcut when the key is already taken, so ⌥↑ / ⌥↓
have to be added by hand:

1. Open Settings › Keymap.
2. Find `Clojure: Extend Selection` and add `⌥↑`.
3. Find `Clojure: Shrink Selection` and add `⌥↓`.

Both commands only run in Clojure editors, so other languages keep the built-in Extend / Shrink
Selection on the same keys.

## Ctrl+K / ⌥⌘K for Kill / Kill Sexp

`Ctrl+K` is taken by Cut to Line End and `⌥⌘K` by Commit and Push, so the plugin can't bind them.
In Settings › Keymap, add `Ctrl+K` to `Clojure: Kill` and `⌥⌘K` to `Clojure: Kill Sexp`. Other
languages keep the built-in actions. `Clojure: Copy as Kill` is already on `Ctrl+Shift+K`.

Allow the plugin's optional `clipboard` permission when asked: Kill, Kill Sexp and Copy as Kill
put the text on the clipboard, and stop before deleting anything without it.

## Navigating into library sources

clojure-lsp's default `zipfile://` URIs don't open in OpenIDEA. Add this to
`~/.config/clojure-lsp/config.edn` (or the project's `.lsp/config.edn`):

```clojure
{:dependency-scheme "jar"}
```

## REPL permission

`Clojure: Start REPL` talks to nREPL over a socket in `~/.cache/open-elliptic/`. Allow the
plugin's optional `ipc:~/.cache/open-elliptic/*` permission when asked (or in Settings › Plugins).
Without it, only the Babashka terminal REPL works.
