//! A tolerant Clojure reader: a flat token stream for highlighting and a form
//! tree for structural editing. Offsets are UTF-8 byte offsets.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Open,
    Close,
    Str,
    Regex,
    Char,
    Number,
    Keyword,
    Symbol,
    Comment,
    /// `'`, `` ` ``, `~`, `~@`, `@`, `^`, `#'`, `#_`, `#=`, `#tag`: applies to the next form.
    Prefix,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    pub kind: Kind,
    pub start: usize,
    pub end: usize,
}

fn is_delimiter(c: char) -> bool {
    c.is_whitespace() || matches!(c, ',' | '(' | ')' | '[' | ']' | '{' | '}' | '"' | ';')
}

pub fn tokenise(text: &str) -> Vec<Token> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let symbol_end = |mut j: usize| {
        while let Some(c) = text[j..].chars().next() {
            if is_delimiter(c) {
                break;
            }
            j += c.len_utf8();
        }
        j
    };
    let string_end = |mut j: usize| {
        while j < b.len() {
            match b[j] {
                b'\\' => j += 2,
                b'"' => return j + 1,
                _ => j += 1,
            }
        }
        b.len()
    };
    while i < b.len() {
        let c = text[i..].chars().next().unwrap();
        let start = i;
        let (kind, end) = match c {
            c if c.is_whitespace() || c == ',' => {
                i += c.len_utf8();
                continue;
            }
            ';' => (Kind::Comment, text[i..].find('\n').map_or(b.len(), |n| i + n)),
            '#' if i == 0 && b.get(1) == Some(&b'!') => (Kind::Comment, text.find('\n').unwrap_or(b.len())),
            '(' | '[' | '{' => (Kind::Open, i + 1),
            ')' | ']' | '}' => (Kind::Close, i + 1),
            '"' => (Kind::Str, string_end(i + 1)),
            '\\' => {
                let next = text[i + 1..].chars().next();
                let j = i + 1 + next.map_or(0, char::len_utf8);
                match next {
                    Some(n) if n.is_alphanumeric() => (Kind::Char, symbol_end(j)),
                    _ => (Kind::Char, j),
                }
            }
            '\'' | '`' | '@' | '^' => (Kind::Prefix, i + 1),
            '~' => (Kind::Prefix, if b.get(i + 1) == Some(&b'@') { i + 2 } else { i + 1 }),
            ':' => (Kind::Keyword, symbol_end(i + 1)),
            '#' => match b.get(i + 1) {
                Some(b'(' | b'{') => (Kind::Open, i + 2),
                Some(b'"') => (Kind::Regex, string_end(i + 2)),
                Some(b'\'' | b'_' | b'=' | b'^') => (Kind::Prefix, i + 2),
                Some(b'#') => (Kind::Symbol, symbol_end(i + 2)),
                Some(b'?') if text[i..].starts_with("#?@(") => (Kind::Open, i + 4),
                Some(b'?') if text[i..].starts_with("#?(") => (Kind::Open, i + 3),
                // `#:ns{…}` namespaced map: the prefix is part of the opener.
                Some(b':') => {
                    let j = symbol_end(i + 2);
                    if b.get(j) == Some(&b'{') { (Kind::Open, j + 1) } else { (Kind::Keyword, j) }
                }
                _ => (Kind::Prefix, symbol_end(i + 1)),
            },
            c if c.is_ascii_digit() => (Kind::Number, symbol_end(i)),
            '+' | '-' if b.get(i + 1).is_some_and(u8::is_ascii_digit) => (Kind::Number, symbol_end(i)),
            _ => (Kind::Symbol, symbol_end(i)),
        };
        let end = end.min(b.len()).max(start + c.len_utf8());
        out.push(Token { kind, start, end });
        i = end;
    }
    out
}

/// A form: an atom, or a collection with its delimiters. `start` includes any
/// reader prefixes (`'`, `#_`, `^`, …).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Form {
    pub start: usize,
    pub end: usize,
    pub kind: Kind,
    /// The opening delimiter (`(`, `#{`, `#?(`, …) of a collection.
    pub open: Option<(usize, usize)>,
    /// The closing delimiter; `None` for atoms and unclosed collections.
    pub close: Option<(usize, usize)>,
    pub children: Vec<Form>,
}

impl Form {
    /// The range between the delimiters.
    pub fn inner(&self) -> Option<(usize, usize)> {
        Some((self.open?.1, self.close.map_or(self.end, |c| c.0)))
    }
}

pub fn parse(text: &str) -> Vec<Form> {
    struct Frame {
        form: Form,
        pending: Option<usize>,
    }
    let root = Form { start: 0, end: text.len(), kind: Kind::Open, open: None, close: None, children: vec![] };
    let mut stack = vec![Frame { form: root, pending: None }];
    for t in tokenise(text) {
        let depth = stack.len();
        let top = stack.last_mut().unwrap();
        match t.kind {
            Kind::Comment => {}
            Kind::Prefix => {
                top.pending.get_or_insert(t.start);
            }
            Kind::Open => {
                let start = top.pending.take().unwrap_or(t.start);
                let form = Form { start, end: text.len(), kind: Kind::Open, open: Some((t.start, t.end)), close: None, children: vec![] };
                stack.push(Frame { form, pending: None });
            }
            Kind::Close if depth > 1 => {
                let mut done = stack.pop().unwrap().form;
                done.close = Some((t.start, t.end));
                done.end = t.end;
                stack.last_mut().unwrap().form.children.push(done);
            }
            Kind::Close => {}
            kind => {
                let start = top.pending.take().unwrap_or(t.start);
                top.form.children.push(Form { start, end: t.end, kind, open: None, close: None, children: vec![] });
            }
        }
    }
    while stack.len() > 1 {
        let done = stack.pop().unwrap().form;
        stack.last_mut().unwrap().form.children.push(done);
    }
    stack.pop().unwrap().form.children
}

/// The collections containing `caret` between their delimiters, outermost first.
pub fn enclosing(forms: &[Form], caret: usize) -> Vec<&Form> {
    let mut path = Vec::new();
    let mut level = forms;
    'descend: loop {
        for f in level {
            if let Some((a, b)) = f.inner() {
                if a <= caret && caret <= b {
                    path.push(f);
                    level = &f.children;
                    continue 'descend;
                }
            }
        }
        return path;
    }
}

fn siblings<'a>(forms: &'a [Form], path: &[&'a Form]) -> &'a [Form] {
    path.last().map_or(forms, |f| &f.children)
}

/// Index of the form at the caret among `level`: the one containing it, else
/// one ending at it, else the next one.
fn index_at(level: &[Form], caret: usize) -> Option<usize> {
    level
        .iter()
        .position(|f| f.start <= caret && caret < f.end)
        .or_else(|| level.iter().position(|f| f.end == caret))
        .or_else(|| level.iter().position(|f| f.start > caret))
}

/// The form at the caret in its innermost collection.
pub fn form_at(forms: &[Form], caret: usize) -> Option<&Form> {
    let level = siblings(forms, &enclosing(forms, caret));
    index_at(level, caret).map(|i| &level[i])
}

/// The top-level form containing or touching the caret.
pub fn top_form_at(forms: &[Form], caret: usize) -> Option<&Form> {
    index_at(forms, caret).map(|i| &forms[i])
}

/// Extend Selection chain at the caret, innermost first: each form, then its contents, outwards.
pub fn selection_ranges(text: &str, caret: usize) -> Vec<(usize, usize)> {
    let forms = parse(text);
    let mut chain = vec![(0, text.len())];
    let mut level = &forms[..];
    while let Some(f) = level
        .iter()
        .find(|f| f.start <= caret && caret < f.end)
        .or_else(|| level.iter().find(|f| f.end == caret))
    {
        chain.push((f.start, f.end));
        match f.inner() {
            Some((a, b)) if a <= caret && caret <= b => {
                chain.push((a, b));
                level = &f.children;
            }
            _ => break,
        }
    }
    chain.dedup();
    chain.retain(|(a, b)| a < b);
    chain.reverse();
    chain
}

/// The namespace of the first `(ns …)` form.
pub fn namespace(text: &str) -> Option<&str> {
    let forms = parse(text);
    forms.iter().find_map(|f| {
        let mut children = f.children.iter().map(|c| &text[c.start..c.end]);
        if f.open.map(|(a, b)| &text[a..b]) != Some("(") || children.next()? != "ns" {
            return None;
        }
        children.find(|c| !c.starts_with('^'))
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

fn edit(start: usize, end: usize, text: &str) -> Edit {
    Edit { start, end, text: text.to_owned() }
}

/// Non-overlapping edits in old offsets, plus the caret in the new text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub edits: Vec<Edit>,
    pub caret: usize,
}

impl Change {
    /// The caret carried along by the edits.
    fn mapped(mut edits: Vec<Edit>, caret: usize) -> Self {
        edits.sort_by_key(|e| e.start);
        let caret = Self::map(&edits, caret);
        Self { edits, caret }
    }

    fn map(edits: &[Edit], at: usize) -> usize {
        let mut new = at as isize;
        for e in edits {
            if e.end <= at {
                new += e.text.len() as isize - (e.end - e.start) as isize;
            } else if e.start < at {
                new -= (at - e.start) as isize;
            }
        }
        new as usize
    }

    pub fn apply(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut at = 0;
        for e in &self.edits {
            out.push_str(&text[at..e.start]);
            out.push_str(&e.text);
            at = e.end;
        }
        out.push_str(&text[at..]);
        out
    }
}

fn closing(open: &str) -> &'static str {
    match open.as_bytes()[open.len() - 1] {
        b'[' => "]",
        b'{' => "}",
        _ => ")",
    }
}

/// A structural editing operation on `text` with the caret (or selection) at
/// `sel`; `None` when it doesn't apply there.
pub fn paredit(op: &str, text: &str, sel: (usize, usize)) -> Option<Change> {
    let forms = parse(text);
    let caret = sel.1;
    let path = enclosing(&forms, caret);
    let level = siblings(&forms, &path);
    let ws = |c: char| c.is_whitespace() || c == ',';
    match op {
        "slurp-forward" => {
            for (depth, list) in path.iter().enumerate().rev() {
                let close = list.close?;
                let outer = siblings(&forms, &path[..depth]);
                if let Some(next) = outer.iter().find(|f| f.start >= list.end) {
                    let delete_to = if list.children.is_empty() { next.start } else { close.1 };
                    let edits = vec![edit(close.0, delete_to, ""), edit(next.end, next.end, &text[close.0..close.1])];
                    return Some(Change::mapped(edits, caret));
                }
            }
            None
        }
        "slurp-backward" => {
            for (depth, list) in path.iter().enumerate().rev() {
                let open = list.open?;
                let outer = siblings(&forms, &path[..depth]);
                if let Some(prev) = outer.iter().rev().find(|f| f.end <= list.start) {
                    let delete_from = if list.children.is_empty() { prev.end } else { open.0 };
                    let edits = vec![edit(prev.start, prev.start, &text[open.0..open.1]), edit(delete_from, open.1, "")];
                    return Some(Change::mapped(edits, caret));
                }
            }
            None
        }
        "barf-forward" => {
            let list = *path.last()?;
            let close = list.close?;
            let last = list.children.last()?;
            let to = list.children.iter().rev().nth(1).map_or(list.open?.1, |f| f.end);
            let pad = if to == last.start { " " } else { "" };
            let close_text = format!("{}{pad}", &text[close.0..close.1]);
            let edits = vec![edit(to, to, &close_text), edit(close.0, close.1, "")];
            Some(Change { edits, caret: caret.min(to) })
        }
        "barf-backward" => {
            let list = *path.last()?;
            let open = list.open?;
            let first = list.children.first()?;
            let to = list.children.get(1).map_or(list.close?.0, |f| f.start);
            let pad = if to == first.end { " " } else { "" };
            let open_text = format!("{pad}{}", &text[open.0..open.1]);
            let edits = vec![edit(open.0, open.1, ""), edit(to, to, &open_text)];
            let change = Change::mapped(edits, caret.max(to));
            Some(change)
        }
        "splice" => {
            let list = *path.last()?;
            let (open, close) = (list.open?, list.close?);
            Some(Change::mapped(vec![edit(list.start, open.1, ""), edit(close.0, close.1, "")], caret))
        }
        "raise" => {
            let list = *path.last()?;
            let form = &list.children[index_at(&list.children, caret)?];
            let raised = &text[form.start..form.end];
            let caret = list.start + caret.clamp(form.start, form.end) - form.start;
            Some(Change { edits: vec![edit(list.start, list.end, raised)], caret })
        }
        "kill-sexp" => {
            let form = &level[index_at(level, caret)?];
            let rest = &text[form.end..];
            let trailing = rest.len() - rest.trim_start_matches([' ', '\t', ',']).len();
            Some(Change { edits: vec![edit(form.start, form.end + trailing, "")], caret: form.start })
        }
        "kill" => {
            let line_end = text[caret..].find('\n').map_or(text.len(), |i| caret + i);
            let end = match level.iter().find(|f| f.kind == Kind::Str && f.start < caret && caret < f.end) {
                Some(s) => (s.end - 1).min(line_end),
                None => {
                    let limit = path.last().map_or(Some(text.len()), |l| l.inner().map(|i| i.1))?;
                    // Take whole forms: one that starts before the line ends takes the rest of its own last line too.
                    let mut end = line_end.min(limit);
                    while let Some(f) = level.iter().find(|f| f.start < end && f.end > end) {
                        end = text[f.end..].find('\n').map_or(text.len(), |i| f.end + i).min(limit);
                    }
                    if end == caret && line_end < limit { line_end + 1 } else { end }
                }
            };
            (end > caret).then(|| Change { edits: vec![edit(caret, end, "")], caret })
        }
        "splice-killing-forward" => {
            let list = *path.last()?;
            let (open, close) = (list.open?, list.close?);
            let from = level.iter().find(|f| f.start < caret && caret < f.end).map_or(caret, |f| f.end);
            let from = open.1 + text[open.1..from].trim_end_matches(ws).len();
            Some(Change::mapped(vec![edit(list.start, open.1, ""), edit(from, close.1, "")], from))
        }
        "splice-killing-backward" => {
            let list = *path.last()?;
            let close = list.close?;
            let to = level.iter().find(|f| f.start < caret && caret < f.end).map_or(caret, |f| f.start);
            let to = close.0 - text[to..close.0].trim_start_matches(ws).len();
            Some(Change { edits: vec![edit(list.start, to, ""), edit(close.0, close.1, "")], caret: list.start })
        }
        "wrap-paren" | "wrap-bracket" | "wrap-brace" => {
            let (open, close) = match op {
                "wrap-paren" => ("(", ")"),
                "wrap-bracket" => ("[", "]"),
                _ => ("{", "}"),
            };
            let (start, end) = if sel.0 != sel.1 {
                sel
            } else {
                match index_at(level, caret) {
                    Some(i) => (level[i].start, level[i].end),
                    None => (caret, caret),
                }
            };
            Some(Change { edits: vec![edit(start, start, open), edit(end, end, close)], caret: start + 1 })
        }
        "wrap-quote" => {
            let (start, end) = if sel.0 != sel.1 { sel } else { level.get(index_at(level, caret)?).map(|f| (f.start, f.end))? };
            let quoted = format!("\"{}\"", text[start..end].replace('\\', "\\\\").replace('"', "\\\""));
            Some(Change { edits: vec![edit(start, end, &quoted)], caret: start + 1 })
        }
        "split" => {
            let (open, close) = match level.iter().find(|f| f.kind == Kind::Str && f.start < caret && caret < f.end) {
                Some(_) => ("\"".to_owned(), "\""),
                None => {
                    let list = *path.last()?;
                    let open = &text[list.open?.0..list.open?.1];
                    (open.to_owned(), closing(open))
                }
            };
            let before = text[..caret].trim_end_matches(ws).len();
            let after = caret + (text[caret..].len() - text[caret..].trim_start_matches(ws).len());
            let replacement = format!("{close} {open}");
            Some(Change { edits: vec![edit(before, after, &replacement)], caret: before + close.len() })
        }
        "join" => {
            let prev = level.iter().rev().find(|f| f.end <= caret)?;
            let next = level.iter().find(|f| f.start >= caret)?;
            let between = &text[prev.end..next.start];
            if !between.chars().all(ws) {
                return None;
            }
            let edits = if prev.kind == Kind::Str && next.kind == Kind::Str {
                vec![edit(prev.end - 1, next.start + 1, "")]
            } else {
                let (pc, no) = (prev.close?, next.open?);
                if closing(&text[no.0..no.1]) != &text[pc.0..pc.1] {
                    return None;
                }
                let gap = if next.children.is_empty() || prev.children.is_empty() { "" } else { " " };
                vec![edit(pc.0, no.1, gap)]
            };
            let caret = edits[0].start;
            Some(Change { edits, caret })
        }
        "move-forward" => {
            let target = match level.iter().find(|f| f.end > caret) {
                Some(f) => f.end,
                None => path.last()?.end,
            };
            Some(Change { edits: vec![], caret: target })
        }
        "move-backward" => {
            let target = match level.iter().rev().find(|f| f.start < caret) {
                Some(f) => f.start,
                None => path.last()?.start,
            };
            Some(Change { edits: vec![], caret: target })
        }
        "forward-out" => Some(Change { edits: vec![], caret: path.last()?.end }),
        "backward-out" => Some(Change { edits: vec![], caret: path.last()?.start }),
        "move-into-forward" => {
            let list = level.iter().find(|f| f.end > caret && f.open.is_some_and(|o| o.0 >= caret))?;
            Some(Change { edits: vec![], caret: list.open?.1 })
        }
        "move-into-backward" => {
            let list = level.iter().rev().find(|f| f.start < caret && f.close.is_some_and(|c| c.1 <= caret))?;
            Some(Change { edits: vec![], caret: list.close?.0 })
        }
        "close-newline" => {
            let list = *path.last()?;
            let close = list.close?.1;
            let line_start = text[..list.start].rfind('\n').map_or(0, |i| i + 1);
            let indent = " ".repeat(text[line_start..list.start].chars().count());
            let gap = text[close..].find(|c: char| !ws(c)).map_or(text.len(), |i| close + i);
            let edits = vec![edit(close, gap, &format!("\n{indent}"))];
            Some(Change { edits, caret: close + 1 + indent.len() })
        }
        "move-form-down" | "move-form-up" => {
            let i = index_at(level, caret)?;
            let j = if op == "move-form-down" { i + 1 } else { i.checked_sub(1)? };
            let (a, b) = (&level[i.min(j)], level.get(i.max(j))?);
            let edits = vec![edit(a.start, a.end, &text[b.start..b.end]), edit(b.start, b.end, &text[a.start..a.end])];
            let moved = &level[i];
            let new_start = if j > i { b.end - moved.end + moved.start } else { a.start };
            Some(Change { edits, caret: new_start + caret.clamp(moved.start, moved.end) - moved.start })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs `op` on `input`, where `|` marks the caret, and shows the caret in the result.
    fn run(op: &str, input: &str) -> Option<String> {
        let caret = input.find('|').unwrap();
        let text = input.replacen('|', "", 1);
        let change = paredit(op, &text, (caret, caret))?;
        let mut out = change.apply(&text);
        out.insert(change.caret, '|');
        Some(out)
    }

    #[test]
    fn structural_operations() {
        let cases = [
            ("slurp-forward", "(a (b|) c)", "(a (b| c))"),
            ("slurp-forward", "(|) c", "(|c)"),
            ("slurp-forward", "((a|)) b", "((a|) b)"),
            ("slurp-backward", "a (b| c)", "(a b| c)"),
            ("barf-forward", "(a b| c)", "(a b|) c"),
            ("barf-forward", "(a|)", "(|) a"),
            ("barf-backward", "(a b| c)", "a (b| c)"),
            ("splice", "(a [b| c] d)", "(a b| c d)"),
            ("splice", "(a #{b| c} d)", "(a b| c d)"),
            ("raise", "(a (b c|) d)", "(a c| d)"),
            ("kill-sexp", "(a |b c)", "(a |c)"),
            ("kill", "(a |b c)", "(a |)"),
            ("kill", "(a \"x|yz\")", "(a \"x|\")"),
            ("kill", "(a |b (c\n d) e\n f)", "(a |\n f)"),
            ("kill", "(a b|\n  c)", "(a b|  c)"),
            ("kill", "|(a)\n(b)", "|\n(b)"),
            ("kill", "|(defmethod f :k [_ {:keys [t]}]\n  (case t\n    \"a\" [\"x\"]))\n", "|\n"),
            ("splice-killing-forward", "(x (a b| c d))", "(x a b|)"),
            ("splice-killing-forward", "(a |b c)", "a|"),
            ("splice-killing-backward", "(x (a b |c d))", "(x |c d)"),
            ("wrap-paren", "(a |b c)", "(a (|b) c)"),
            ("wrap-bracket", "|x", "[|x]"),
            ("wrap-quote", "|a\\b", "\"|a\\\\b\""),
            ("split", "(a b| c)", "(a b)| (c)"),
            ("split", "\"ab|cd\"", "\"ab\"| \"cd\""),
            ("join", "(a b)| (c)", "(a b| c)"),
            ("join", "\"ab\" |\"cd\"", "\"ab|cd\""),
            ("move-forward", "(|a b)", "(a| b)"),
            ("move-forward", "(a b|) c", "(a b)| c"),
            ("move-backward", "(a b|)", "(a |b)"),
            ("forward-out", "(a (b|) c)", "(a (b)| c)"),
            ("backward-out", "(a (b|) c)", "(a |(b) c)"),
            ("move-into-forward", "(a| b [c d])", "(a b [|c d])"),
            ("move-into-backward", "({:a 1} b| c)", "({:a 1|} b c)"),
            ("close-newline", "(let [x 1]\n  (f| x) y)", "(let [x 1]\n  (f x)\n  |y)"),
            ("move-form-down", "(|aa b c)", "(b |aa c)"),
            ("move-form-up", "(a b |cc)", "(a |cc b)"),
        ];
        for (op, input, want) in cases {
            assert_eq!(run(op, input).as_deref(), Some(want), "{op} on {input}");
        }
        assert_eq!(run("slurp-forward", "(a|)"), None);
        assert_eq!(run("join", "(a) |[b]"), None);
    }

    #[test]
    fn selection_chain() {
        let text = "(ns a) (defn f [x] (inc 'x))";
        let at = text.find("'x").unwrap() + 1;
        let got: Vec<_> = selection_ranges(text, at).into_iter().map(|(a, b)| &text[a..b]).collect();
        assert_eq!(got, ["'x", "inc 'x", "(inc 'x)", "defn f [x] (inc 'x)", "(defn f [x] (inc 'x))", text]);
        assert_eq!(selection_ranges(text, 0)[0], (0, 6));
    }

    #[test]
    fn reader() {
        let src = "(ns ^:no-doc foo.bar) #_(x) 'a #\"r\\\"x\" \\a \\space :k ; c\n#{1 -2} #?(:clj 1) #:a{:b 1}";
        let kinds: Vec<_> = tokenise(src).iter().map(|t| (t.kind, &src[t.start..t.end])).collect();
        assert!(kinds.contains(&(Kind::Regex, "#\"r\\\"x\"")));
        assert!(kinds.contains(&(Kind::Char, "\\space")));
        assert!(kinds.contains(&(Kind::Number, "-2")));
        assert!(kinds.contains(&(Kind::Open, "#?(")));
        assert!(kinds.contains(&(Kind::Open, "#:a{")));
        assert_eq!(namespace(src), Some("foo.bar"));
        let forms = parse(src);
        assert_eq!(&src[forms[1].start..forms[1].end], "#_(x)");
        assert_eq!(top_form_at(&forms, 3).map(|f| &src[f.start..f.end]), Some("(ns ^:no-doc foo.bar)"));
        assert_eq!(form_at(&forms, 0).map(|f| f.start), Some(0));
    }
}
