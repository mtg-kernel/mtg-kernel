//! PR4 round B4 (Neon's review of b6ca04b60): one read path, enforced by a
//! source scan that covers its whole area by directory (ruling 2) and reads
//! tokens, not text (ruling 3).
//!
//! The area is every `.rs` file under `src/cube_*` (submodules included) and
//! under the cube launcher, pod runner and deck-signal examples
//! (`examples/cube_training_launcher*`, `examples/cube_pod_runner*`,
//! `examples/cube_deck_signal*`), so a new file there is scanned with no list
//! to update. A file declared only under `#[cfg(test)]` (directly, or by such
//! a file) is test code and is left out, as is any `#[cfg(test)]` item inside a
//! scanned file. A small lexer drops comments, strings and chars, so braces or
//! calls inside them neither hide nor fake a read. Every raw read (`fs::read`,
//! `fs::read_to_string`, `fs::read_dir`, `.read_dir()`, `fs::metadata`,
//! `File::open`, `File::options`, `OpenOptions::`), every `use` of `std::fs`
//! that imports a read function, a glob or an alias, and every type alias of
//! `File` or `OpenOptions` fails the scan unless it is allowed for its file
//! and function, with its count and a reason. The Python twin is
//! `tools/cube_v1/tests/test_input_reads.py`.
//!
//! PR4 round B5 (Neon's review of fcc5278b9, class B): a raw identifier
//! (`fs::r#read`) is read by its name; a qualified `<File>::open`,
//! `.metadata()`, `Path::metadata`, `Path::read_dir` and `fs::copy` are raw
//! reads too; a rename of `File`, `OpenOptions`, `fs` or a read function is
//! one in any `use`; a precise-capturing `use<..>` bound is no `use`
//! declaration; an inner `#![cfg(test)]` makes a file test code only at its
//! top (inside an inline module, the rest of that module); and a file stays
//! scanned when any declaration chain outside `#[cfg(test)]` reaches it.
//! Limits, by construction: a path pasted by `macro_rules!` (`$m::$f`), a
//! file brought in by `include!`, and a read helper outside the area are not
//! seen (the report lists them); std's `OpenOptions` has no `Default`
//! (`derive(Clone, Debug)` in 1.94.1), so `OpenOptions::new()` and
//! `File::options()` are its only builders.

use super::*;
use std::collections::{BTreeMap, BTreeSet};

// ---------------------------------------------------------------------------
// The lexer

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Tok {
    /// An identifier or keyword.
    Ident(String),
    /// A raw identifier (`r#name`), by its name: never a keyword.
    RawIdent(String),
    /// A string literal's text, escapes as written.
    Str(String),
    /// A char, byte or number literal.
    Lit,
    /// `::`.
    PathSep,
    Punct(char),
}

pub(super) struct Token {
    pub(super) tok: Tok,
    pub(super) line: usize,
}

fn ident_start(c: char) -> bool {
    c == '_' || c.is_alphabetic()
}

fn ident_char(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

/// The tokens of Rust source `text`, comments dropped and literals reduced.
pub(super) fn lex(text: &str) -> Vec<Token> {
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let at = |i: usize, s: &str| {
        s.chars()
            .enumerate()
            .all(|(k, c)| chars.get(i + k) == Some(&c))
    };
    let mut out = Vec::new();
    let mut i = 0;
    let mut line = 1;
    while i < n {
        let c = chars[i];
        let start = line;
        if c == '\n' {
            line += 1;
            i += 1;
            continue;
        }
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if at(i, "//") {
            while i < n && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if at(i, "/*") {
            let mut depth = 0;
            while i < n {
                if at(i, "/*") {
                    depth += 1;
                    i += 2;
                } else if at(i, "*/") {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    line += usize::from(chars[i] == '\n');
                    i += 1;
                }
            }
            continue;
        }
        // A raw string (r"..", r#".."#, br"..", cr".."), or a raw identifier.
        let prefix = if at(i, "br") || at(i, "cr") {
            2
        } else if c == 'r' {
            1
        } else {
            0
        };
        if prefix > 0 && matches!(chars.get(i + prefix), Some('"') | Some('#')) {
            let mut j = i + prefix;
            let mut hashes = 0;
            while chars.get(j) == Some(&'#') {
                hashes += 1;
                j += 1;
            }
            if chars.get(j) == Some(&'"') {
                let body = j + 1;
                j = body;
                while j < n
                    && !(chars[j] == '"' && (0..hashes).all(|k| chars.get(j + 1 + k) == Some(&'#')))
                {
                    line += usize::from(chars[j] == '\n');
                    j += 1;
                }
                out.push(Token {
                    tok: Tok::Str(chars[body..j.min(n)].iter().collect()),
                    line: start,
                });
                i = j + 1 + hashes;
                continue;
            }
            if prefix == 1 && hashes == 1 && chars.get(i + 2).is_some_and(|&c| ident_start(c)) {
                let mut j = i + 2;
                while j < n && ident_char(chars[j]) {
                    j += 1;
                }
                out.push(Token {
                    tok: Tok::RawIdent(chars[i + 2..j].iter().collect()),
                    line: start,
                });
                i = j;
                continue;
            }
        }
        // A string (".." , b"..", c"..").
        let quote = if c == '"' {
            Some(i + 1)
        } else if (c == 'b' || c == 'c') && chars.get(i + 1) == Some(&'"') {
            Some(i + 2)
        } else {
            None
        };
        if let Some(body) = quote {
            let mut j = body;
            while j < n && chars[j] != '"' {
                if chars[j] == '\\' {
                    j += 1;
                }
                line += usize::from(chars.get(j) == Some(&'\n'));
                j += 1;
            }
            out.push(Token {
                tok: Tok::Str(chars[body..j.min(n)].iter().collect()),
                line: start,
            });
            i = j + 1;
            continue;
        }
        // A char or byte ('x', '\n', '\u{1F600}', b'x'), or a lifetime or label.
        let tick = if c == '\'' {
            Some(i + 1)
        } else if c == 'b' && chars.get(i + 1) == Some(&'\'') {
            Some(i + 2)
        } else {
            None
        };
        if let Some(j) = tick {
            if chars.get(j) == Some(&'\\') {
                let mut k = j + 2;
                while k < n && chars[k] != '\'' {
                    k += 1;
                }
                out.push(Token {
                    tok: Tok::Lit,
                    line: start,
                });
                i = k + 1;
                continue;
            }
            if chars.get(j + 1) == Some(&'\'') {
                out.push(Token {
                    tok: Tok::Lit,
                    line: start,
                });
                i = j + 2;
                continue;
            }
            // A lifetime or a label: the quote alone is dropped.
            i += 1;
            continue;
        }
        if c.is_ascii_digit() {
            let mut j = i;
            while j < n && ident_char(chars[j]) {
                j += 1;
            }
            if chars.get(j) == Some(&'.') && chars.get(j + 1).is_some_and(|c| c.is_ascii_digit()) {
                j += 1;
                while j < n && ident_char(chars[j]) {
                    j += 1;
                }
            }
            out.push(Token {
                tok: Tok::Lit,
                line: start,
            });
            i = j;
            continue;
        }
        if ident_start(c) {
            let mut j = i;
            while j < n && ident_char(chars[j]) {
                j += 1;
            }
            out.push(Token {
                tok: Tok::Ident(chars[i..j].iter().collect()),
                line: start,
            });
            i = j;
            continue;
        }
        if at(i, "::") {
            out.push(Token {
                tok: Tok::PathSep,
                line: start,
            });
            i += 2;
            continue;
        }
        out.push(Token {
            tok: Tok::Punct(c),
            line: start,
        });
        i += 1;
    }
    out
}

// ---------------------------------------------------------------------------
// The scan of one file

/// A raw read: its line, the function it is in (or `(module)`), and its kind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Hit {
    pub(super) line: usize,
    pub(super) function: String,
    pub(super) call: String,
}

/// An out-of-line module declared by a file: its name, its `#[path]`, and
/// whether it is declared under `#[cfg(test)]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ModDecl {
    pub(super) name: String,
    pub(super) path: Option<String>,
    pub(super) test_only: bool,
}

#[derive(Debug, Default)]
pub(super) struct FileScan {
    pub(super) hits: Vec<Hit>,
    pub(super) modules: Vec<ModDecl>,
    /// `#![cfg(test)]`: the whole file is test code.
    pub(super) test_file: bool,
}

/// A keyword or plain identifier `name` (a raw identifier is never a keyword).
fn ident(tok: &Tok, name: &str) -> bool {
    matches!(tok, Tok::Ident(text) if text == name)
}

/// The name of an identifier, raw or not.
fn name_of(tok: &Tok) -> Option<&str> {
    match tok {
        Tok::Ident(text) | Tok::RawIdent(text) => Some(text.as_str()),
        _ => None,
    }
}

/// An identifier named `name`, raw or not.
fn named(tok: &Tok, name: &str) -> bool {
    name_of(tok) == Some(name)
}

const FS_READS: &[&str] = &["read", "read_to_string", "read_dir", "metadata", "copy"];

/// Splits the tokens of a predicate list at its top-level commas.
fn top_level_args(tokens: &[Tok]) -> Vec<&[Tok]> {
    let mut args = Vec::new();
    let mut depth = 0i32;
    let mut from = 0;
    for (k, tok) in tokens.iter().enumerate() {
        match tok {
            Tok::Punct('(') | Tok::Punct('[') => depth += 1,
            Tok::Punct(')') | Tok::Punct(']') => depth -= 1,
            Tok::Punct(',') if depth == 0 => {
                args.push(&tokens[from..k]);
                from = k + 1;
            }
            _ => {}
        }
    }
    if from < tokens.len() {
        args.push(&tokens[from..]);
    }
    args
}

/// Whether a `cfg` predicate holds only under test: `test`, or `all(..)`
/// with `test` among its arguments (`any(test, ..)` and `not(test)` do not).
fn requires_test(predicate: &[Tok]) -> bool {
    match predicate {
        [Tok::Ident(name)] => name == "test",
        [Tok::Ident(all), Tok::Punct('('), args @ .., Tok::Punct(')')] if all == "all" => {
            top_level_args(args).into_iter().any(requires_test)
        }
        _ => false,
    }
}

/// Whether an attribute's tokens (inside its brackets) are a test-only `cfg`.
fn test_only_attribute(attribute: &[Tok]) -> bool {
    match attribute {
        [Tok::Ident(cfg), Tok::Punct('('), predicate @ .., Tok::Punct(')')] if cfg == "cfg" => {
            requires_test(predicate)
        }
        _ => false,
    }
}

/// The `#[path = ".."]` of an attribute's tokens, if it is one.
fn path_attribute(attribute: &[Tok]) -> Option<String> {
    match attribute {
        [Tok::Ident(path), Tok::Punct('='), Tok::Str(value)] if path == "path" => {
            Some(value.clone())
        }
        _ => None,
    }
}

/// The index just past the `]` closing the attribute whose `[` is at `open`.
fn attribute_end(tokens: &[Token], open: usize) -> usize {
    let mut depth = 0;
    let mut k = open;
    while k < tokens.len() {
        match tokens[k].tok {
            Tok::Punct('[') => depth += 1,
            Tok::Punct(']') => {
                depth -= 1;
                if depth == 0 {
                    return k + 1;
                }
            }
            _ => {}
        }
        k += 1;
    }
    k
}

/// `mod NAME ;` (after an optional visibility) at `k`: its name.
fn module_declaration(tokens: &[Token], mut k: usize) -> Option<String> {
    if tokens.get(k).is_some_and(|t| ident(&t.tok, "pub")) {
        k += 1;
        if tokens.get(k).is_some_and(|t| t.tok == Tok::Punct('(')) {
            while tokens.get(k).is_some_and(|t| t.tok != Tok::Punct(')')) {
                k += 1;
            }
            k += 1;
        }
    }
    match (tokens.get(k), tokens.get(k + 1), tokens.get(k + 2)) {
        (Some(m), Some(name), Some(semi))
            if ident(&m.tok, "mod") && semi.tok == Tok::Punct(';') =>
        {
            match &name.tok {
                Tok::Ident(name) => Some(name.clone()),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The index just past the item that starts at `k`: through its `;` or `,`
/// at its own depth, or its first `{ .. }` block; an enclosing close ends it
/// unconsumed.
fn item_end(tokens: &[Token], mut k: usize) -> usize {
    let mut depth = 0i32;
    while k < tokens.len() {
        match tokens[k].tok {
            Tok::Punct('(') | Tok::Punct('[') => depth += 1,
            Tok::Punct('{') => depth += 1,
            Tok::Punct(')') | Tok::Punct(']') | Tok::Punct('}') => {
                if depth == 0 {
                    return k;
                }
                depth -= 1;
                if depth == 0 && tokens[k].tok == Tok::Punct('}') {
                    return k + 1;
                }
            }
            Tok::Punct(';') | Tok::Punct(',') if depth == 0 => return k + 1,
            _ => {}
        }
        k += 1;
    }
    k
}

/// Scans one Rust file.
pub(super) fn scan_source(text: &str) -> FileScan {
    let tokens = lex(text);
    let mut scan = FileScan::default();
    let mut depth = 0usize;
    let mut nesting = 0usize;
    // (name, brace depth of its body)
    let mut functions: Vec<(String, usize)> = Vec::new();
    // (name, paren depth at `fn`)
    let mut pending: Option<(String, usize)> = None;
    let mut path_attr: Option<String> = None;
    let mut k = 0;
    while k < tokens.len() {
        let tok = &tokens[k].tok;
        let line = tokens[k].line;
        let n1 = tokens.get(k + 1).map(|t| &t.tok);
        let n2 = tokens.get(k + 2).map(|t| &t.tok);
        let n3 = tokens.get(k + 3).map(|t| &t.tok);
        // `#![..]`: an inner attribute. `#![cfg(test)]` at the top of a file
        // makes the file test code; inside a block (an inline module), only
        // the rest of that block (PR4 round B5).
        if *tok == Tok::Punct('#') && n1 == Some(&Tok::Punct('!')) && n2 == Some(&Tok::Punct('[')) {
            let end = attribute_end(&tokens, k + 2);
            let attribute: Vec<Tok> = tokens[k + 3..end - 1]
                .iter()
                .map(|t| t.tok.clone())
                .collect();
            if test_only_attribute(&attribute) {
                if depth == 0 {
                    // PR5: the file is test code. Its module declarations are
                    // still read, so what it declares is reached as test code
                    // too; its hits are dropped at the end.
                    scan.test_file = true;
                    k = end;
                    continue;
                }
                let mut j = end;
                let mut open = 0usize;
                while j < tokens.len() {
                    match tokens[j].tok {
                        Tok::Punct('{') => open += 1,
                        Tok::Punct('}') if open == 0 => break,
                        Tok::Punct('}') => open -= 1,
                        _ => {}
                    }
                    j += 1;
                }
                // The block's own `}` is read as usual.
                k = j;
                continue;
            }
            k = end;
            continue;
        }
        if *tok == Tok::Punct('#') && n1 == Some(&Tok::Punct('[')) {
            let end = attribute_end(&tokens, k + 1);
            let attribute: Vec<Tok> = tokens[k + 2..end - 1]
                .iter()
                .map(|t| t.tok.clone())
                .collect();
            if test_only_attribute(&attribute) {
                // The item it gates is test code: its further attributes, then the item.
                let mut j = end;
                let mut gated_path = path_attr.take();
                while tokens.get(j).is_some_and(|t| t.tok == Tok::Punct('#'))
                    && tokens.get(j + 1).is_some_and(|t| t.tok == Tok::Punct('['))
                {
                    let close = attribute_end(&tokens, j + 1);
                    let attribute: Vec<Tok> = tokens[j + 2..close - 1]
                        .iter()
                        .map(|t| t.tok.clone())
                        .collect();
                    if let Some(path) = path_attribute(&attribute) {
                        gated_path = Some(path);
                    }
                    j = close;
                }
                if let Some(name) = module_declaration(&tokens, j) {
                    scan.modules.push(ModDecl {
                        name,
                        path: gated_path,
                        test_only: true,
                    });
                }
                k = item_end(&tokens, j);
                continue;
            }
            if let Some(path) = path_attribute(&attribute) {
                path_attr = Some(path);
            }
            k = end;
            continue;
        }
        if ident(tok, "mod") {
            if let Some(name) = module_declaration(&tokens, k) {
                scan.modules.push(ModDecl {
                    name,
                    path: path_attr.take(),
                    test_only: false,
                });
            }
        }
        let function = functions
            .last()
            .map(|(name, _)| name.clone())
            .or_else(|| pending.as_ref().map(|(name, _)| name.clone()))
            .unwrap_or_else(|| "(module)".to_owned());
        let mut hit = |call: String| {
            scan.hits.push(Hit {
                line,
                function: function.clone(),
                call,
            })
        };
        // A `use` declaration (not a precise-capturing `use<..>` bound),
        // through its `;`, or up to a `{` that opens a block rather than a
        // use group (PR4 round B5).
        if ident(tok, "use") && n1 != Some(&Tok::Punct('<')) {
            let mut j = k + 1;
            let mut statement = Vec::new();
            while j < tokens.len() && tokens[j].tok != Tok::Punct(';') {
                if tokens[j].tok == Tok::Punct('{') && tokens[j - 1].tok != Tok::PathSep {
                    break;
                }
                statement.push(tokens[j].tok.clone());
                j += 1;
            }
            let fs_at = statement.iter().position(|t| named(t, "fs"));
            if let Some(at) = fs_at {
                if statement[at + 1..].iter().any(|t| {
                    name_of(t).is_some_and(|name| FS_READS.contains(&name)) || *t == Tok::Punct('*')
                }) {
                    hit("use std::fs::<read>".to_owned());
                }
            }
            // A rename: anything, in a `use` naming fs; or fs, File,
            // OpenOptions or a read function anywhere.
            if statement.windows(3).any(|w| {
                ident(&w[1], "as")
                    && !ident(&w[2], "_")
                    && (fs_at.is_some()
                        || name_of(&w[0]).is_some_and(|name| {
                            matches!(name, "fs" | "File" | "OpenOptions")
                                || FS_READS.contains(&name)
                        }))
            }) {
                hit("use std::fs .. as".to_owned());
            }
            path_attr = None;
            k = if tokens.get(j).is_some_and(|t| t.tok == Tok::Punct(';')) {
                j + 1
            } else {
                j
            };
            continue;
        }
        if ident(tok, "type") {
            // A type alias, through its `;`.
            let mut j = k + 1;
            let mut aliases_a_handle = false;
            while j < tokens.len() && tokens[j].tok != Tok::Punct(';') {
                aliases_a_handle |=
                    named(&tokens[j].tok, "File") || named(&tokens[j].tok, "OpenOptions");
                j += 1;
            }
            if aliases_a_handle {
                hit("type alias of File or OpenOptions".to_owned());
            }
            k = j + 1;
            continue;
        }
        // The raw reads. A qualified path (`<File>::open`) reads as `File::open`.
        let (sep, target) = if n1 == Some(&Tok::Punct('>')) {
            (n2, n3)
        } else {
            (n1, n2)
        };
        let target = target.and_then(name_of);
        if named(tok, "fs") && n1 == Some(&Tok::PathSep) {
            if let Some(name) = n2.and_then(name_of).filter(|name| FS_READS.contains(name)) {
                hit(format!("fs::{name}"));
            }
        } else if named(tok, "File") && sep == Some(&Tok::PathSep) {
            if let Some(name) = target.filter(|name| matches!(*name, "open" | "options")) {
                hit(format!("File::{name}"));
            }
        } else if named(tok, "OpenOptions") && sep == Some(&Tok::PathSep) {
            hit("OpenOptions::".to_owned());
        } else if (named(tok, "Path") || named(tok, "PathBuf")) && sep == Some(&Tok::PathSep) {
            if let Some(name) = target.filter(|name| matches!(*name, "metadata" | "read_dir")) {
                hit(format!("{}::{name}", name_of(tok).unwrap_or_default()));
            }
        } else if *tok == Tok::Punct('.') && n1.and_then(name_of) == Some("read_dir") {
            hit(".read_dir".to_owned());
        } else if *tok == Tok::Punct('.')
            && n1.and_then(name_of) == Some("metadata")
            && n2 == Some(&Tok::Punct('('))
        {
            hit(".metadata()".to_owned());
        }
        match tok {
            Tok::Ident(word) if word == "fn" => {
                if let Some(name) = n1.and_then(name_of) {
                    pending = Some((name.to_owned(), nesting));
                }
            }
            Tok::Punct('(') | Tok::Punct('[') => nesting += 1,
            Tok::Punct(')') | Tok::Punct(']') => nesting = nesting.saturating_sub(1),
            Tok::Punct('{') => {
                depth += 1;
                if let Some((name, _)) = pending.take() {
                    functions.push((name, depth));
                }
                path_attr = None;
            }
            Tok::Punct('}') => {
                if functions.last().is_some_and(|(_, at)| *at == depth) {
                    functions.pop();
                }
                depth = depth.saturating_sub(1);
                path_attr = None;
            }
            Tok::Punct(';') => {
                if pending.as_ref().is_some_and(|(_, at)| *at == nesting) {
                    pending = None;
                }
                path_attr = None;
            }
            _ => {}
        }
        k += 1;
    }
    if scan.test_file {
        // A `#![cfg(test)]` file reads nothing in production, and everything
        // it declares is test code.
        scan.hits.clear();
        for decl in &mut scan.modules {
            decl.test_only = true;
        }
    }
    scan
}

// ---------------------------------------------------------------------------
// The area

/// The example groups the scan covers, by file or folder name prefix.
const EXAMPLE_PREFIXES: &[&str] = &[
    "cube_training_launcher",
    "cube_pod_runner",
    "cube_deck_signal",
];

fn rust_files_under(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files_under(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// Every `.rs` file of the area, by directory: `src/cube_*` (files and
/// folders) and the example groups.
pub(super) fn area_files(crate_root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let groups: [(&str, fn(&str) -> bool); 2] = [
        ("src", |name| name.starts_with("cube_")),
        ("examples", |name| {
            EXAMPLE_PREFIXES
                .iter()
                .any(|prefix| name.starts_with(prefix))
        }),
    ];
    for (dir, keep) in groups {
        for entry in fs::read_dir(crate_root.join(dir)).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if !keep(&name) {
                continue;
            }
            if path.is_dir() {
                rust_files_under(&path, &mut files);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                files.push(path);
            }
        }
    }
    files.sort();
    files
}

/// The file a module declaration of `file` names: `#[path]` is relative to
/// the declaring file's folder; otherwise a crate root or `mod.rs` declares
/// beside itself, any other file in a folder of its own name.
fn module_file(crate_root: &Path, file: &Path, decl: &ModDecl) -> PathBuf {
    let folder = file.parent().unwrap();
    if let Some(path) = &decl.path {
        return folder.join(path);
    }
    let name = file.file_name().unwrap().to_string_lossy();
    let crate_root_file = folder == crate_root.join("examples").as_path()
        || (folder == crate_root.join("src").as_path() && name == "lib.rs");
    let base = if crate_root_file || name == "mod.rs" || name == "main.rs" {
        folder.to_path_buf()
    } else {
        folder.join(file.file_stem().unwrap())
    };
    let flat = base.join(format!("{}.rs", decl.name));
    if flat.exists() {
        flat
    } else {
        base.join(&decl.name).join("mod.rs")
    }
}

/// The area's test code, by reachability from the crate roots (`src/lib.rs`
/// and each example root): a file is production when a chain of declarations
/// outside `#[cfg(test)]` reaches it through production files, and test code
/// when only chains through a `#[cfg(test)]` declaration or a `#![cfg(test)]`
/// file reach it (PR4 round B5: a file declared both ways stays scanned). A
/// file nothing declares is scanned. Only declarations into the area are
/// followed; one from an area file naming a file that does not exist fails
/// the scan, so a wrong resolution cannot pass silently.
pub(super) fn test_only_files(crate_root: &Path, files: &[PathBuf]) -> BTreeSet<PathBuf> {
    let area: BTreeSet<&PathBuf> = files.iter().collect();
    let lib = crate_root.join("src").join("lib.rs");
    let examples = crate_root.join("examples");
    let mut stack: Vec<(PathBuf, bool)> = std::iter::once(lib.clone())
        .chain(
            files
                .iter()
                .filter(|file| file.parent() == Some(examples.as_path()))
                .cloned(),
        )
        .map(|root| (root, true))
        .collect();
    let mut scans: BTreeMap<PathBuf, FileScan> = BTreeMap::new();
    let mut production = BTreeSet::new();
    let mut reached = BTreeSet::new();
    while let Some((file, chain_is_production)) = stack.pop() {
        let scan = scans
            .entry(file.clone())
            .or_insert_with(|| scan_source(&fs::read_to_string(&file).unwrap()));
        // PR5 (PR4 round B5 advisory): a file that is itself `#![cfg(test)]` is
        // test code however it is declared, so it never enters `production`.
        let newly_production =
            chain_is_production && !scan.test_file && production.insert(file.clone());
        let newly_reached = reached.insert(file.clone());
        if !newly_production && !newly_reached {
            continue;
        }
        let file_is_production = production.contains(&file);
        for decl in &scan.modules {
            let declared = module_file(crate_root, &file, decl);
            if file != lib {
                assert!(
                    declared.exists(),
                    "{} declares module {} at {}, which does not exist",
                    file.display(),
                    decl.name,
                    declared.display()
                );
            }
            if area.contains(&declared) {
                stack.push((declared, file_is_production && !decl.test_only));
            }
        }
    }
    reached
        .difference(&production)
        .filter(|file| area.contains(file))
        .cloned()
        .collect()
}

// ---------------------------------------------------------------------------
// The allowlist

/// The raw reads the read path allows, each for its file and function, with
/// its count and its reason: the read path's own internals, outputs and
/// locks (opened to write or to lock, never read as inputs), and the running
/// executable hashed for its own pin.
const ALLOWED: &[(&str, &str, &str, usize, &str)] = &[
    // The read path itself.
    (
        "src/cube_training_driver_v1.rs",
        "open_regular_file_v1",
        "File::open",
        1,
        "the library's one open: after symlink_metadata shows a regular file",
    ),
    (
        "src/cube_training_driver_v1.rs",
        "read_directory_v1",
        "fs::read_dir",
        1,
        "the library's one listing: after symlink_metadata shows a directory",
    ),
    (
        "src/cube_read_plan_v1.rs",
        "read_regular",
        "fs::read",
        1,
        "the read plan's read_regular: after symlink_metadata shows a regular file",
    ),
    (
        "src/cube_read_plan_v1.rs",
        "read_dir_if_present",
        "fs::read_dir",
        1,
        "the read plan's listing, names only (read_sets.py's _names_if_present): an absent folder, a \
         dangling link included, lists none; a folder or a link to one lists its names; anything else is \
         refused, as listing it fails on every platform. A file named is read only through read_regular, \
         and an execution slot, a supervisor journal folder and check_prep_retry's done/ are checked by \
         exec_slot_present (their own metadata) before they are listed or probed",
    ),
    (
        "src/cube_draft_build_v1/card_index.rs",
        "read_v1",
        "File::open",
        1,
        "the D1 table's capped read: after symlink_metadata shows a regular file of at most 64 MiB; the \
         opened handle is checked again and the read capped at 64 MiB plus one byte",
    ),
    (
        "examples/cube_training_launcher/calibrate.rs",
        "read_execution",
        "fs::read_dir",
        1,
        "a ring execution's names and each entry's own type (DirEntry::file_type, no link followed), after \
         require_directory shows exec-<e> a directory by its own metadata",
    ),
    (
        "examples/cube_pod_runner/worker.rs",
        "read_progress",
        "OpenOptions::",
        1,
        "a worker heartbeat, opened read-only (non-blocking on Unix) only after symlink_metadata shows a \
         regular file; the handle is checked again and the read capped",
    ),
    // An opened handle's own metadata (File::metadata): no path is looked up.
    (
        "examples/cube_pod_runner/worker.rs",
        "read_progress",
        ".metadata()",
        1,
        "the opened heartbeat handle's own metadata (File::metadata), checked again after the open",
    ),
    (
        "examples/cube_training_launcher_v1.rs",
        "read_table_bytes",
        ".metadata()",
        1,
        "the opened table handle's own metadata (File::metadata), for its size cap",
    ),
    (
        "src/cube_draft_build_v1/card_index.rs",
        "read_v1",
        ".metadata()",
        1,
        "the opened table handle's own metadata (File::metadata), checked again after the open",
    ),
    (
        "src/cube_training_resume_v1.rs",
        "acquire",
        ".metadata()",
        1,
        "runner.lock's opened handle's own metadata (File::metadata), to refuse a link (#1161)",
    ),
    // Outputs and locks: opened to write or to lock, their bytes never read.
    (
        "src/cube_training_driver_v1.rs",
        "replace_bytes",
        "OpenOptions::",
        1,
        "an output: a staging file created new (write, create_new), then renamed over its target",
    ),
    (
        "src/cube_training_driver_v1.rs",
        "sync_directory",
        "File::open",
        1,
        "opens a store directory to fsync it (Unix); reads nothing",
    ),
    (
        "src/cube_training_resume_v1.rs",
        "acquire",
        "OpenOptions::",
        1,
        "runner.lock, opened without following a link (open_no_follow, #1161) after unlinked_entry, and \
         locked; its bytes are never read",
    ),
    (
        "src/cube_read_plan_v1.rs",
        "create",
        "OpenOptions::",
        1,
        "an output: a pod progress journal created new (create_new, write)",
    ),
    (
        "src/cube_human_draft_build_v1.rs",
        "serve_draft_build",
        "OpenOptions::",
        1,
        "an output: a fresh private pod journal created new (write, create_new)",
    ),
    (
        "examples/cube_training_launcher/calibrate.rs",
        "take_lock",
        "OpenOptions::",
        1,
        "the calibration run's lock file, created if absent and locked; its bytes are never read",
    ),
    (
        "examples/cube_training_launcher/m5.rs",
        "lock_preparation",
        "OpenOptions::",
        1,
        "the lineage's preparation lock file, created if absent and locked; its bytes are never read",
    ),
    (
        "examples/cube_training_launcher/reads.rs",
        "take_lock",
        "OpenOptions::",
        1,
        "a read set's lock file, created if absent and locked; its bytes are never read",
    ),
    (
        "examples/cube_deck_signal_v1.rs",
        "worker",
        "OpenOptions::",
        1,
        "an output: the worker's games part, created or appended (create, append)",
    ),
    (
        "examples/cube_deck_signal_v1.rs",
        "complete_lines",
        "OpenOptions::",
        1,
        "an output: a part's torn last line cut (write, set_len), its bytes read through \
         open_regular_file_v1",
    ),
    (
        "examples/cube_deck_signal_v1.rs",
        "supervise",
        "OpenOptions::",
        1,
        "an output: a died worker's game line appended to its part (append)",
    ),
    // The running executable, hashed for its own pin: not an input.
    (
        "examples/cube_training_launcher_v1.rs",
        "load",
        "fs::read",
        1,
        "the running launcher (env::current_exe), hashed against the shakedown inputs' binary pin",
    ),
    (
        "examples/cube_training_launcher/m5.rs",
        "admit",
        "fs::read",
        1,
        "the running launcher (env::current_exe), hashed against the build record",
    ),
    (
        "examples/cube_pod_runner_v1.rs",
        "load_verification",
        "fs::read",
        1,
        "the running pod runner (env::current_exe), hashed as its binary pin when none is given",
    ),
    (
        "src/cube_seat_package_v1.rs",
        "load",
        "File::open",
        1,
        "the running executable (env::current_exe), hashed for the package's binary binding",
    ),
];

fn crate_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn relative(crate_root: &Path, path: &Path) -> String {
    path.strip_prefix(crate_root)
        .unwrap()
        .to_string_lossy()
        .replace('\\', "/")
}

/// Ruling 2: every raw read in the area is an allowed one, with its count.
#[test]
fn b4_no_raw_input_read_outside_the_read_path() {
    let root = crate_root();
    let files = area_files(&root);
    let test_only = test_only_files(&root, &files);
    let scanned: Vec<&PathBuf> = files
        .iter()
        .filter(|file| !test_only.contains(*file))
        .collect();
    let names: BTreeSet<String> = scanned.iter().map(|file| relative(&root, file)).collect();
    // The area is found by directory: the files the B3 list named, and those it missed.
    for expected in [
        "src/cube_training_driver_v1.rs",
        "src/cube_training_resume_v1.rs",
        "src/cube_read_plan_v1/shakedown.rs",
        "src/cube_owner_view_v1/cli.rs",
        "src/cube_seat_package_v1.rs",
        "examples/cube_pod_runner_v1.rs",
        "examples/cube_pod_runner/worker.rs",
        "examples/cube_deck_signal_v1.rs",
        "examples/cube_training_launcher/calibrate.rs",
    ] {
        assert!(names.contains(expected), "{expected} is not scanned");
    }
    // Test code is left out: these test files are declared under #[cfg(test)].
    for excluded in [
        "examples/cube_training_launcher/tests.rs",
        "examples/cube_training_launcher/b4_tests.rs",
        "src/cube_read_plan_v1/tests.rs",
        "src/cube_training_driver_pr4_tests_v1.rs",
        "examples/cube_pod_runner/preflight_tests.rs",
    ] {
        assert!(
            !names.contains(excluded),
            "{excluded} is test code, yet scanned"
        );
    }
    let mut found: BTreeMap<(String, String, String), Vec<usize>> = BTreeMap::new();
    for file in &scanned {
        for hit in scan_source(&fs::read_to_string(file).unwrap()).hits {
            found
                .entry((relative(&root, file), hit.function, hit.call))
                .or_default()
                .push(hit.line);
        }
    }
    let mut problems = Vec::new();
    for ((file, function, call), lines) in &found {
        let allowed = ALLOWED
            .iter()
            .find(|(f, func, c, _, _)| f == file && func == function && c == call);
        match allowed {
            Some((_, _, _, count, reason)) if *count == lines.len() && !reason.is_empty() => {}
            Some((_, _, _, count, _)) => problems.push(format!(
                "{file}: {function}: {call} at lines {lines:?}: {} found, {count} allowed",
                lines.len()
            )),
            None => problems.push(format!(
                "{file}: {function}: {call} at lines {lines:?}: a raw read outside the read path"
            )),
        }
    }
    for (file, function, call, _, _) in ALLOWED {
        if !found.contains_key(&(file.to_string(), function.to_string(), call.to_string())) {
            problems.push(format!(
                "{file}: {function}: {call}: allowed but not found (stale)"
            ));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// Ruling 3: the scan reads tokens, so neither a brace or a call inside a
/// string, char or comment, nor an alias, a turbofish, spacing or a builder
/// hides a read; test items are skipped and test files left out.
#[test]
fn b4_the_scan_reads_tokens_not_text() {
    let source = r####"use std::fs as filesystem;
use std::fs::{read, File as Handle};
use std::os::unix::fs::OpenOptionsExt as _;
use std::fs::{self, File, OpenOptions};
type Opener = std::fs::OpenOptions;
fn a(p: &Path) -> io::Result<()> {
    let s = "fs::read(p) { {";
    let c = '{';
    let q = '\'';
    /* fs::read(p) { /* nested } */ */
    // fs::read(p) {
    let r = r#"fs::read(p) "{"#;
    fs :: read :: < &Path > (p)?;
    Ok(())
}
#[cfg(test)]
mod tests {
    fn t() { let s = "}"; fs::read(p); }
}
fn b<'a>(p: &'a Path) {
    OpenOptions::new().read(true).open(p);
    File::options().read(true).open(p);
    std::fs::File::open(p);
    p.read_dir();
    fs::metadata(p);
    fs::read_to_string(p);
}
#[cfg(all(test, target_arch = "x86_64"))]
fn c() { fs::read(p); }
#[cfg(any(test, feature = "x"))]
fn d() { fs::read_dir(p); }
#[cfg(not(test))]
fn e(o: &mut fs::OpenOptions) { fs::read(p); }
#[cfg(test)]
#[path = "elsewhere.rs"]
mod gated;
mod plain;
fn f(p: &Path) -> impl Sized + use<'_> {
    File::open(p)
}
fn g(p: &Path) {
    fs::r#read(p);
    <File>::open(p);
    <fs::File>::options();
    p.metadata();
    let m = config.metadata.len();
    Path::read_dir(p);
    PathBuf::metadata(p);
    fs::copy(p, q);
}
use File as Handle2;
mod inner {
    #![cfg(test)]
    fn t() { fs::read(p); }
}
fn after_inner() { fs::read_to_string(p); }
"####;
    let scan = scan_source(source);
    let hits: Vec<(usize, &str, &str)> = scan
        .hits
        .iter()
        .map(|hit| (hit.line, hit.function.as_str(), hit.call.as_str()))
        .collect();
    assert_eq!(
        hits,
        vec![
            (1, "(module)", "use std::fs .. as"),
            (2, "(module)", "use std::fs::<read>"),
            (2, "(module)", "use std::fs .. as"),
            (5, "(module)", "type alias of File or OpenOptions"),
            (13, "a", "fs::read"),
            (21, "b", "OpenOptions::"),
            (22, "b", "File::options"),
            (23, "b", "File::open"),
            (24, "b", ".read_dir"),
            (25, "b", "fs::metadata"),
            (26, "b", "fs::read_to_string"),
            (31, "d", "fs::read_dir"),
            (33, "e", "fs::read"),
            (39, "f", "File::open"),
            (42, "g", "fs::read"),
            (43, "g", "File::open"),
            (44, "g", "File::options"),
            (45, "g", ".metadata()"),
            (47, "g", "Path::read_dir"),
            (48, "g", "PathBuf::metadata"),
            (49, "g", "fs::copy"),
            (51, "(module)", "use std::fs .. as"),
            (56, "after_inner", "fs::read_to_string"),
        ]
    );
    // The inline `mod tests { .. }` is skipped as a test item, and declares no file.
    assert_eq!(
        scan.modules,
        vec![
            ModDecl {
                name: "gated".to_owned(),
                path: Some("elsewhere.rs".to_owned()),
                test_only: true
            },
            ModDecl {
                name: "plain".to_owned(),
                path: None,
                test_only: false
            },
        ]
    );
    let test_file = scan_source("#![cfg(test)]\nfn f() { fs::read(p); }\n");
    assert!(test_file.test_file);
    assert!(test_file.hits.is_empty());
}

/// PR5 (PR4 round B5 advisory): a file that starts with `#![cfg(test)]` is
/// test code even when a production declaration reaches it, and so is what it
/// declares; a production file beside it stays scanned.
#[test]
fn pr5_a_cfg_test_file_declared_in_production_is_test_code() {
    let scratch = Scratch::new();
    let root = &scratch.0;
    let write = |path: &str, text: &str| {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    write("src/lib.rs", "pub mod cube_b;\npub mod cube_c;\n");
    write(
        "src/cube_b.rs",
        "#![cfg(test)]\nmod sub;\nfn t() { fs::read(q); }\n",
    );
    write("src/cube_b/sub.rs", "fn s() {}\n");
    write("src/cube_c.rs", "fn live() { fs::read(q); }\n");
    fs::create_dir_all(root.join("examples")).unwrap();
    let files = area_files(root);
    let test_only: BTreeSet<String> = test_only_files(root, &files)
        .iter()
        .map(|file| relative(root, file))
        .collect();
    assert_eq!(
        test_only,
        BTreeSet::from(["src/cube_b.rs", "src/cube_b/sub.rs"].map(str::to_owned))
    );
    // The test file's hits are dropped, and its declarations are read as test
    // code.
    let scan = scan_source(&fs::read_to_string(root.join("src/cube_b.rs")).unwrap());
    assert!(scan.test_file && scan.hits.is_empty());
    assert_eq!(
        scan.modules,
        vec![ModDecl {
            name: "sub".to_owned(),
            path: None,
            test_only: true
        }]
    );
}

/// PR4 round B5 (class B): test files by reachability. A file declared both
/// under `#[cfg(test)]` and outside it stays scanned; what only a test
/// declaration or a test file declares is test code; a file nothing declares
/// is scanned; an inner `#![cfg(test)]` of an inline module hides that module
/// only.
#[test]
fn b4_test_files_are_found_by_reachability() {
    let scratch = Scratch::new();
    let root = &scratch.0;
    let write = |path: &str, text: &str| {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    write("src/lib.rs", "pub mod cube_a;\npub mod other;\n");
    write(
        "src/cube_a.rs",
        "#[cfg(test)]\n#[path = \"cube_shared.rs\"]\nmod t;\n#[path = \"cube_shared.rs\"]\nmod p;\n\
         #[cfg(test)]\nmod tests;\nmod inner {\n    #![cfg(test)]\n    fn x() { fs::read(q); }\n}\n\
         fn live() { fs::read(q); }\n",
    );
    write("src/cube_shared.rs", "fn shared() {}\n");
    write("src/cube_a/tests.rs", "mod deeper;\n");
    write("src/cube_a/tests/deeper.rs", "fn deep() {}\n");
    write("src/cube_orphan.rs", "fn orphan() {}\n");
    write(
        "examples/cube_pod_runner_v1.rs",
        "#[cfg(test)]\n#[path = \"cube_pod_runner/t.rs\"]\nmod t;\n",
    );
    write("examples/cube_pod_runner/t.rs", "fn t() {}\n");
    let files = area_files(root);
    let test_only: BTreeSet<String> = test_only_files(root, &files)
        .iter()
        .map(|file| relative(root, file))
        .collect();
    assert_eq!(
        test_only,
        BTreeSet::from(
            [
                "examples/cube_pod_runner/t.rs",
                "src/cube_a/tests.rs",
                "src/cube_a/tests/deeper.rs"
            ]
            .map(str::to_owned)
        )
    );
    let hits = scan_source(&fs::read_to_string(root.join("src/cube_a.rs")).unwrap()).hits;
    assert_eq!(
        hits,
        vec![Hit {
            line: 12,
            function: "live".to_owned(),
            call: "fs::read".to_owned()
        }]
    );
}
