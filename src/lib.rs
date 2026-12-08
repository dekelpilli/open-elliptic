mod nrepl;
mod reader;

use openidea_plugin::semantic_tokens::{Document, SemanticToken, SemanticTokens, TokenKind};
use openidea_plugin::{language_features, Error, Invocation, PickItem, Plugin, Position, Range, TextEdit, TextEditor, host, register_plugin, text};
use openidea_plugin::views::{View, ViewEvent, Viewport, Views};
use reader::{Form, Kind};
use std::collections::HashMap;

const REPL: &str = "clojure-repl";
const OUTPUT: &str = "Clojure REPL";
const CONSOLE: &str = "repl-console";
const HISTORY: usize = 500;
const NREPL_VERSION: &str = "1.8.0";

#[derive(Default)]
struct OpenElliptic {
    /// nREPL session per socket.
    sessions: HashMap<String, String>,
    /// Console messages, oldest first.
    history: Vec<String>,
    /// Selections that Extend Selection grew from, and the one it last made (path, version, range).
    extended: Vec<(usize, usize)>,
    extended_to: Option<(String, u64, (usize, usize))>,
}

/// What to evaluate, and where it came from.
struct Eval<'a> {
    op: &'a str,
    code: String,
    ns: Option<String>,
    path: String,
    line: u32,
    column: u32,
}

impl Plugin for OpenElliptic {
    fn run_command(&mut self, id: &str, ctx: &Invocation, arg: Option<&str>) -> Result<Option<String>, Error> {
        match id {
            "repl-start" => return start_repl(ctx),
            "repl-prepare" => return prepare_repl(ctx, arg.ok_or("run a Clojure REPL configuration instead")?),
            _ => {}
        }
        let editor = ctx.editor().ok_or("no editor is open")?;
        let doc = editor.document()?;
        let sel = editor.selections()?.into_iter().next().ok_or("no caret")?;
        let (start, caret) = (byte(&doc.text, sel.start)?, byte(&doc.text, sel.end)?);
        let ns = reader::namespace(&doc.text).map(str::to_owned);
        let form_eval = |f: Option<&Form>| -> Result<Eval, Error> {
            let f = f.ok_or("no form at the caret")?;
            let at = text::position(&doc.text, f.start);
            Ok(Eval { op: "eval", code: doc.text[f.start..f.end].to_owned(), ns: ns.clone(), path: editor.path(), line: at.line + 1, column: at.character + 1 })
        };
        let code_eval = |code: String| Eval { op: "eval", code, ns: None, path: editor.path(), line: 1, column: 1 };
        let eval = match id {
            "repl-send-top-form" => form_eval(reader::top_form_at(&reader::parse(&doc.text), caret))?,
            "repl-send-form" => form_eval(reader::form_at(&reader::parse(&doc.text), caret))?,
            "repl-load-file" => Eval { op: "load-file", ..code_eval(doc.text.clone()) },
            "repl-switch-ns" => code_eval(format!("(in-ns '{})", ns.clone().ok_or("this file has no (ns …) form")?)),
            "repl-run-ns-tests" => {
                let ns = ns.clone().ok_or("this file has no (ns …) form")?;
                self.send(ctx, Eval { op: "load-file", ..code_eval(doc.text.clone()) })?;
                code_eval(format!("(do (require 'clojure.test) (clojure.test/run-tests '{ns}))"))
            }
            "extend-selection" | "shrink-selection" => {
                return self.select(&editor, id == "extend-selection", &doc.text, doc.version, (start.min(caret), start.max(caret)));
            }
            op => {
                let copy_only = op == "copy-as-kill";
                let op = if copy_only { "kill" } else { op };
                let change = reader::paredit(op, &doc.text, (start.min(caret), start.max(caret))).ok_or("nothing to do here")?;
                if matches!(op, "kill" | "kill-sexp") {
                    let e = &change.edits[0];
                    let killed = &doc.text[e.start..e.end];
                    host::copy_to_clipboard(if op == "kill-sexp" { killed.trim_end() } else { killed }).map_err(|e| match e {
                        Error::Denied(_) => "allow the clipboard permission in Settings › Plugins".into(),
                        e => e,
                    })?;
                    if copy_only {
                        return Ok(None);
                    }
                }
                return apply(&editor, doc.version, &doc.text, &change);
            }
        };
        self.send(ctx, eval)
    }
}

impl OpenElliptic {
fn select(&mut self, editor: &TextEditor, extend: bool, text: &str, version: u64, sel: (usize, usize)) -> Result<Option<String>, Error> {
    let here = Some((editor.path(), version, sel));
    if self.extended_to != here {
        self.extended.clear();
    }
    let next = if extend {
        let next = reader::selection_ranges(text, sel.0)
            .into_iter()
            .find(|&(a, b)| a <= sel.0 && sel.1 <= b && (a, b) != sel)
            .ok_or("nothing to do here")?;
        self.extended.push(sel);
        next
    } else {
        self.extended.pop().ok_or("nothing to do here")?
    };
    self.extended_to = Some((editor.path(), version, next));
    editor.set_selections(&[Range { start: text::position(text, next.0), end: text::position(text, next.1) }])?;
    Ok(None)
}

    /// Evaluates through the project's nREPL socket, else types into the terminal REPL.
    fn send(&mut self, ctx: &Invocation, eval: Eval) -> Result<Option<String>, Error> {
        let socket = socket(ctx)?;
        let client = match nrepl::Client::connect(&socket) {
            Ok(c) => c,
            Err(Error::Denied(cap)) => return Err(Error::Denied(cap)),
            Err(e) => {
                let code = if eval.op == "load-file" { format!("(load-file {})", quote(&eval.path)) } else { eval.code };
                return host::write_terminal(REPL, &format!("{code}\n"))
                    .map(|()| None)
                    .map_err(|_| Error::Failed(format!("no REPL is running ({e}): start one with Clojure: Start REPL")));
            }
        };
        let reply = self.evaluate(socket, client, &eval)?;
        if reply.failed {
            host::reveal_view(CONSOLE)?;
            return Err("evaluation failed: see the Clojure REPL console".into());
        }
        let last = reply.values.last().map_or("nil", String::as_str);
        Ok(Some(if last.chars().count() > 200 { format!("{}…", last.chars().take(200).collect::<String>()) } else { last.to_owned() }))
    }

    /// Evaluates `eval` in the socket's session and records it in the console and output channel.
    fn evaluate(&mut self, socket: String, mut client: nrepl::Client, eval: &Eval) -> Result<nrepl::Reply, Error> {
        let task = host::begin_task("Evaluating in the REPL", true);
        let mut keep_going = || {
            task.report(0, None, None);
            !task.is_cancelled()
        };
        let mut reply = None;
        for _ in 0..2 {
            let session = match self.sessions.get(&socket) {
                Some(s) => s.clone(),
                None => {
                    let s = client.clone_session()?;
                    self.sessions.insert(socket.clone(), s.clone());
                    s
                }
            };
            let file_name = eval.path.rsplit('/').next().unwrap_or(&eval.path);
            let mut fields = vec![("op", eval.op), ("session", session.as_str())];
            if eval.op == "load-file" {
                fields.extend([("file", eval.code.as_str()), ("file-path", eval.path.as_str()), ("file-name", file_name)]);
            } else {
                fields.extend([("code", eval.code.as_str()), ("file", eval.path.as_str())]);
                if let Some(ns) = &eval.ns {
                    fields.push(("ns", ns));
                }
            }
            let mut m = nrepl::msg(&fields);
            if let (nrepl::Value::Dict(entries), "eval") = (&mut m, eval.op) {
                entries.push(("line".into(), nrepl::Value::Int(eval.line.into())));
                entries.push(("column".into(), nrepl::Value::Int(eval.column.into())));
            }
            match client.request(m, &mut keep_going) {
                Err(Error::NotFound(_)) => {
                    self.sessions.remove(&socket);
                }
                r => {
                    reply = Some(r?);
                    break;
                }
            }
        }
        let reply = reply.ok_or("the nREPL session could not be created")?;
        let shown = if eval.op == "load-file" { format!("(load-file {})", quote(&eval.path)) } else { eval.code.clone() };
        let ns = reply.ns.as_deref().or(eval.ns.as_deref()).unwrap_or("user").to_owned();
        let mut log = format!("{ns}=> {shown}\n{}", reply.out);
        if !log.ends_with('\n') {
            log.push('\n');
        }
        for v in &reply.values {
            log.push_str(v);
            log.push('\n');
        }
        host::output_append(OUTPUT, &log)?;
        self.post(serde_json::json!({ "op": "result", "ns": ns, "code": shown, "out": reply.out, "values": reply.values, "failed": reply.failed }));
        Ok(reply)
    }

    /// Sends `m` to the console and keeps it for a console that opens later.
    fn post(&mut self, m: serde_json::Value) {
        let m = m.to_string();
        // The console may not be open: it asks for the history when it is.
        let _ = host::post_view_message(CONSOLE, &m);
        if self.history.len() == HISTORY {
            self.history.remove(0);
        }
        self.history.push(m);
    }

    /// A message from the console page.
    fn console(&mut self, ctx: &Invocation, msg: &str) -> Result<(), Error> {
        let msg: serde_json::Value = serde_json::from_str(msg).map_err(|e| Error::Invalid(e.to_string()))?;
        match msg["op"].as_str() {
            Some("ready") => {
                self.history.iter().try_for_each(|m| host::post_view_message(CONSOLE, m))
            }
            Some("eval") => {
                let code = msg["code"].as_str().unwrap_or_default().to_owned();
                let socket = socket(ctx)?;
                let eval = Eval { op: "eval", code, ns: None, path: "REPL".into(), line: 1, column: 1 };
                if let Err(e) = nrepl::Client::connect(&socket).and_then(|client| self.evaluate(socket, client, &eval)) {
                    let message = format!("{e}: start a REPL with a Clojure REPL run configuration or Clojure: Start REPL");
                    self.post(serde_json::json!({ "op": "error", "code": eval.code, "message": message }));
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

impl Views for OpenElliptic {
    fn render(&mut self, _view: &str, _viewport: Option<Viewport>, _ctx: &Invocation) -> Result<View, Error> {
        Ok(View::message("The REPL console is the plugin's page."))
    }

    fn handle(&mut self, view: &str, event: ViewEvent, ctx: &Invocation) -> Result<(), Error> {
        match event {
            ViewEvent::Message(m) if view == CONSOLE => self.console(ctx, &m),
            _ => Ok(()),
        }
    }
}

/// The project's nREPL socket, under `~/.cache/open-elliptic/`.
fn socket(ctx: &Invocation) -> Result<String, Error> {
    let root = ctx.project().ok_or("open a project first")?.root()?;
    Ok(format!("~/.cache/open-elliptic/{}.sock", socket_name(&root)))
}

fn socket_name(root: &str) -> String {
    // FNV-1a: stable across runs, unlike std's hasher.
    let hash = root.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    format!("{hash:016x}")
}

/// Clojure that starts an nREPL server on `name`'s socket and blocks.
fn nrepl_server(name: &str) -> String {
    format!(
        "(let [f (java.io.File. (System/getProperty \"user.home\") \".cache/open-elliptic/{name}.sock\")] \
         (.mkdirs (.getParentFile f)) (.delete f) (require 'nrepl.cmdline) \
         ((resolve 'nrepl.cmdline/-main) \"--socket\" (str f)))"
    )
}

/// Clojure that forwards `name`'s socket to the nREPL server at `host`:`port`, one connection per client.
fn nrepl_proxy(name: &str, host: &str, port: u16) -> String {
    format!(
        "(let [f (java.io.File. (System/getProperty \"user.home\") \".cache/open-elliptic/{name}.sock\") \
         server (java.nio.channels.ServerSocketChannel/open java.net.StandardProtocolFamily/UNIX)] \
         (.mkdirs (.getParentFile f)) (.delete f) (.bind server (java.net.UnixDomainSocketAddress/of (.toPath f))) \
         (println \"Forwarding\" (str f) \"to\" {target}) \
         (while true (let [c (.accept server)] (future (try (with-open [c c s (java.net.Socket. {host} {port})] \
         (let [pipe (fn [in out] (future (try (let [b (byte-array 65536)] \
         (loop [] (let [n (.read in b)] (when (pos? n) (.write out b 0 n) (.flush out) (recur))))) (catch Exception _)) \
         (.close c) (.close s)))] \
         (pipe (java.nio.channels.Channels/newInputStream c) (.getOutputStream s)) \
         @(pipe (.getInputStream s) (java.nio.channels.Channels/newOutputStream c)))) \
         (catch Exception e (println \"Connection failed:\" (.getMessage e))))))))",
        host = quote(host),
        target = quote(&format!("{host}:{port}")),
    )
}

/// The program and arguments that run `code` with nREPL on the classpath, with extra aliases (Clojure CLI)
/// or profiles (Leiningen).
fn repl_command(tool: &str, aliases: &str, code: &str) -> Result<(String, Vec<String>), Error> {
    let aliases: Vec<&str> = aliases.split([',', ':', ' ']).filter(|a| !a.is_empty()).collect();
    let mut args: Vec<String> = Vec::new();
    match tool {
        "lein" => {
            if !aliases.is_empty() {
                args.push("with-profile".into());
                args.push(aliases.iter().map(|a| format!("+{a}")).collect::<Vec<_>>().join(","));
            }
            let dep = format!("[nrepl/nrepl \"{NREPL_VERSION}\"]");
            args.extend(["update-in", ":dependencies", "conj", &dep, "--", "run", "-m", "clojure.main", "-e", code].map(String::from));
        }
        "clojure" => {
            let deps = format!("{{:deps {{nrepl/nrepl {{:mvn/version \"{NREPL_VERSION}\"}}}}}}");
            let main = format!("-M{}", aliases.iter().map(|a| format!(":{a}")).collect::<String>());
            args.extend(["-Sdeps", &deps, &main, "-e", code].map(String::from));
        }
        t => return Err(Error::Invalid(format!("unknown REPL tool: {t}"))),
    }
    Ok((tool.to_owned(), args))
}

/// `prepareCommand` of the Local and Remote REPL configurations: the command line for `snapshot`.
fn prepare_repl(ctx: &Invocation, snapshot: &str) -> Result<Option<String>, Error> {
    let project = ctx.project().ok_or("open a project first")?;
    let snap: serde_json::Value = serde_json::from_str(snapshot).map_err(|e| Error::Invalid(e.to_string()))?;
    let param = |k: &str| snap["params"][k].as_str().map(str::trim).filter(|s| !s.is_empty());
    let name = socket_name(&project.root()?);
    let tool = match param("tool") {
        Some(t) => t,
        None if project.exists("project.clj")? => "lein",
        None => "clojure",
    };
    let code = if snap["typeId"] == "repl-remote" {
        let host = param("host").unwrap_or("localhost");
        let port = match param("port") {
            Some(p) => p.to_owned(),
            None => project.read_file(".nrepl-port").map_err(|_| "set a port: the project has no .nrepl-port file")?,
        };
        let port = port.trim().parse().map_err(|_| Error::Invalid(format!("not a port: {port}")))?;
        nrepl_proxy(&name, host, port)
    } else {
        nrepl_server(&name)
    };
    let (command, args) = repl_command(tool, param("aliases").unwrap_or(""), &code)?;
    let _ = host::reveal_view(CONSOLE);
    Ok(Some(serde_json::json!({ "command": command, "args": args }).to_string()))
}

fn byte(text: &str, pos: Position) -> Result<usize, Error> {
    text::offset(text, pos).ok_or_else(|| Error::Invalid("caret outside the document".into()))
}

fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

fn apply(editor: &TextEditor, version: u64, old: &str, change: &reader::Change) -> Result<Option<String>, Error> {
    let edits: Vec<TextEdit> = change
        .edits
        .iter()
        .map(|e| TextEdit { range: Range { start: text::position(old, e.start), end: text::position(old, e.end) }, text: e.text.clone() })
        .collect();
    if !edits.is_empty() {
        editor.apply_edits(version, &edits)?;
    }
    let caret = text::position(&change.apply(old), change.caret);
    editor.set_selections(&[Range { start: caret, end: caret }])?;
    Ok(None)
}

fn start_repl(ctx: &Invocation) -> Result<Option<String>, Error> {
    let project = ctx.project().ok_or("open a project first")?;
    let server = nrepl_server(&socket_name(&project.root()?));
    let tools = [
        ("project.clj", "lein", "Leiningen nREPL"),
        ("deps.edn", "clojure", "Clojure CLI nREPL"),
        ("bb.edn", "bb", "Babashka REPL (terminal)"),
    ];
    let mut found: Vec<_> = tools.iter().filter(|t| project.exists(t.0).unwrap_or(false)).collect();
    if found.is_empty() {
        found.push(&tools[1]);
    }
    let (_, program, _) = if found.len() == 1 {
        found[0]
    } else {
        let items: Vec<PickItem> =
            found.iter().map(|t| PickItem { key: t.1.into(), label: t.2.into(), description: Some(t.0.into()) }).collect();
        let key = host::pick("Start REPL with", &items)?.ok_or(Error::Cancelled)?;
        found.into_iter().find(|t| t.1 == key).ok_or(Error::Cancelled)?
    };
    let cmd = match *program {
        "bb" => host::Command::new("bb").arg("repl"),
        tool => {
            let (program, args) = repl_command(tool, "", &server)?;
            host::Command::new(&program).args(&args)
        }
    };
    host::open_terminal_session(REPL, "Clojure REPL", &cmd)?;
    Ok(None)
}

impl SemanticTokens for OpenElliptic {
    fn semantic_tokens(&mut self, doc: &Document) -> Vec<SemanticToken> {
        semantic_tokens(&doc.text)
    }
}

fn semantic_tokens(src: &str) -> Vec<SemanticToken> {
    let mut discarded = Vec::new();
    collect_discarded(src, &reader::parse(src), &mut discarded);
    let lines = Lines::new(src);
    let mut out = Vec::new();
    let mut push = |start: usize, end: usize, kind: TokenKind| {
        // A token covers one line: split multi-line strings and comments.
        let mut at = start;
        for piece in src[start..end].split_inclusive('\n') {
            let to = at + piece.trim_end_matches(['\n', '\r']).len();
            if to > at {
                out.push(SemanticToken::new(Range { start: lines.position(src, at), end: lines.position(src, to) }, kind));
            }
            at += piece.len();
        }
    };
    let mut discard = discarded.iter().peekable();
    for t in reader::tokenise(src) {
        while discard.next_if(|d| d.1 <= t.start).is_some() {}
        if let Some(&&(a, b)) = discard.peek() {
            if a <= t.start {
                if a == t.start {
                    push(a, b, TokenKind::Comment);
                }
                continue;
            }
        }
        let kind = match t.kind {
            Kind::Comment => TokenKind::Comment,
            Kind::Str | Kind::Char => TokenKind::String,
            Kind::Regex => TokenKind::Regexp,
            Kind::Number => TokenKind::Number,
            Kind::Keyword => TokenKind::Keyword,
            Kind::Symbol if matches!(&src[t.start..t.end], "nil" | "true" | "false") => TokenKind::Keyword,
            _ => continue,
        };
        push(t.start, t.end, kind);
    }
    out
}

/// Outermost `#_` forms, in order.
fn collect_discarded(src: &str, forms: &[Form], out: &mut Vec<(usize, usize)>) {
    for f in forms {
        if src[f.start..].starts_with("#_") {
            out.push((f.start, f.end));
        } else {
            collect_discarded(src, &f.children, out);
        }
    }
}

impl language_features::LanguageFeatures for OpenElliptic {
    fn selection_ranges(&mut self, doc: &language_features::Document, at: Position) -> Vec<Range> {
        let Ok(caret) = byte(&doc.text, at) else { return Vec::new() };
        let lines = Lines::new(&doc.text);
        reader::selection_ranges(&doc.text, caret)
            .into_iter()
            .map(|(a, b)| Range { start: lines.position(&doc.text, a), end: lines.position(&doc.text, b) })
            .collect()
    }
}

struct Lines(Vec<usize>);

impl Lines {
    fn new(src: &str) -> Self {
        Self(std::iter::once(0).chain(src.match_indices('\n').map(|(i, _)| i + 1)).collect())
    }

    fn position(&self, src: &str, at: usize) -> Position {
        let line = self.0.partition_point(|&s| s <= at) - 1;
        Position { line: line as u32, character: src[self.0[line]..at].encode_utf16().count() as u32 }
    }
}

register_plugin!(OpenElliptic, semantic_tokens, language_features, views);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repl_commands_add_aliases_and_profiles() {
        let (_, lein) = repl_command("lein", ":dev, test", "(x)").unwrap();
        assert_eq!(lein[..3], ["with-profile", "+dev,+test", "update-in"]);
        assert_eq!(lein.last().unwrap(), "(x)");
        let (_, clj) = repl_command("clojure", "dev:test", "(x)").unwrap();
        assert_eq!(clj[2..], ["-M:dev:test", "-e", "(x)"]);
        assert_eq!(repl_command("clojure", "", "(x)").unwrap().1[2], "-M");
        assert!(repl_command("bb", "", "(x)").is_err());
    }

    #[test]
    fn highlights_lexical_tokens_and_discarded_forms() {
        let src = "(def x \"a\nb\") #_(foo :k) :k nil ; é\n";
        let got: Vec<_> = semantic_tokens(src)
            .into_iter()
            .map(|t| (t.range.start.line, t.range.start.character, t.range.end.character, t.kind))
            .collect();
        assert_eq!(
            got,
            [
                (0, 7, 9, TokenKind::String),
                (1, 0, 2, TokenKind::String),
                (1, 4, 14, TokenKind::Comment),
                (1, 15, 17, TokenKind::Keyword),
                (1, 18, 21, TokenKind::Keyword),
                (1, 22, 25, TokenKind::Comment),
            ]
        );
    }
}
