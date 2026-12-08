mod nrepl;
mod reader;

use openidea_plugin::semantic_tokens::{Document, SemanticToken, SemanticTokens, TokenKind};
use openidea_plugin::{language_features, Error, Invocation, PickItem, Plugin, Position, Range, TextEdit, TextEditor, host, register_plugin, text};
use reader::{Form, Kind};
use std::collections::HashMap;

const REPL: &str = "clojure-repl";
const OUTPUT: &str = "Clojure REPL";
const NREPL_VERSION: &str = "1.8.0";

#[derive(Default)]
struct OpenElliptic {
    /// nREPL session per socket.
    sessions: HashMap<String, String>,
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
    fn run_command(&mut self, id: &str, ctx: &Invocation, _arg: Option<&str>) -> Result<Option<String>, Error> {
        if id == "repl-start" {
            return start_repl(ctx);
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
        let mut client = match nrepl::Client::connect(&socket) {
            Ok(c) => c,
            Err(Error::Denied(cap)) => return Err(Error::Denied(cap)),
            Err(e) => {
                let code = if eval.op == "load-file" { format!("(load-file {})", quote(&eval.path)) } else { eval.code };
                return host::write_terminal(REPL, &format!("{code}\n"))
                    .map(|()| None)
                    .map_err(|_| Error::Failed(format!("no REPL is running ({e}): start one with Clojure: Start REPL")));
            }
        };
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
        let shown = if eval.op == "load-file" { format!("(load-file {})", quote(&eval.path)) } else { eval.code };
        let mut log = format!("{}=> {shown}\n{}", reply.ns.as_deref().or(eval.ns.as_deref()).unwrap_or("user"), reply.out);
        if !log.ends_with('\n') {
            log.push('\n');
        }
        for v in &reply.values {
            log.push_str(v);
            log.push('\n');
        }
        host::output_append(OUTPUT, &log)?;
        if reply.failed {
            host::output_reveal(OUTPUT)?;
            return Err("evaluation failed: see the Clojure REPL output".into());
        }
        let last = reply.values.last().map_or("nil", String::as_str);
        Ok(Some(if last.chars().count() > 200 { format!("{}…", last.chars().take(200).collect::<String>()) } else { last.to_owned() }))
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
    let cmd = host::Command::new(program);
    let cmd = match *program {
        "lein" => cmd.args(["update-in", ":dependencies", "conj", &format!("[nrepl/nrepl \"{NREPL_VERSION}\"]"), "--", "run", "-m", "clojure.main", "-e", &server]),
        "clojure" => cmd.args(["-Sdeps", &format!("{{:deps {{nrepl/nrepl {{:mvn/version \"{NREPL_VERSION}\"}}}}}}"), "-M", "-e", &server]),
        _ => cmd.arg("repl"),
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

register_plugin!(OpenElliptic, semantic_tokens, language_features);

#[cfg(test)]
mod tests {
    use super::*;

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
