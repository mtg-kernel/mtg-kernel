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

use super::*;
use std::collections::{BTreeMap, BTreeSet};

// ---------------------------------------------------------------------------
// The lexer

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Tok {
    /// An identifier or keyword (a raw identifier keeps its `r#`).
    Ident(String),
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
                    tok: Tok::Ident(chars[i..j].iter().collect()),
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

fn ident(tok: &Tok, name: &str) -> bool {
    matches!(tok, Tok::Ident(text) if text == name)
}

const FS_READS: &[&str] = &["read", "read_to_string", "read_dir", "metadata"];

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
        // `#![..]`: an inner attribute; `#![cfg(test)]` makes the file test code.
        if *tok == Tok::Punct('#') && n1 == Some(&Tok::Punct('!')) && n2 == Some(&Tok::Punct('[')) {
            let end = attribute_end(&tokens, k + 2);
            let attribute: Vec<Tok> = tokens[k + 3..end - 1]
                .iter()
                .map(|t| t.tok.clone())
                .collect();
            if test_only_attribute(&attribute) {
                scan.test_file = true;
                scan.hits.clear();
                return scan;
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
        match tok {
            Tok::Ident(word) if word == "use" => {
                // A `use` statement, through its `;`.
                let mut j = k + 1;
                let mut statement = Vec::new();
                while j < tokens.len() && tokens[j].tok != Tok::Punct(';') {
                    statement.push(tokens[j].tok.clone());
                    j += 1;
                }
                if let Some(at) = statement.iter().position(|t| ident(t, "fs")) {
                    let after = &statement[at + 1..];
                    if after.iter().any(|t| match t {
                        Tok::Ident(name) => FS_READS.contains(&name.as_str()),
                        Tok::Punct('*') => true,
                        _ => false,
                    }) {
                        hit("use std::fs::<read>".to_owned());
                    }
                    if statement.windows(2).any(|pair| {
                        ident(&pair[0], "as")
                            && !matches!(&pair[1], Tok::Ident(name) if name == "_")
                    }) {
                        hit("use std::fs .. as".to_owned());
                    }
                }
                path_attr = None;
                k = j + 1;
                continue;
            }
            Tok::Ident(word) if word == "type" => {
                // A type alias, through its `;`.
                let mut j = k + 1;
                let mut aliases_a_handle = false;
                while j < tokens.len() && tokens[j].tok != Tok::Punct(';') {
                    aliases_a_handle |=
                        ident(&tokens[j].tok, "File") || ident(&tokens[j].tok, "OpenOptions");
                    j += 1;
                }
                if aliases_a_handle {
                    hit("type alias of File or OpenOptions".to_owned());
                }
                k = j + 1;
                continue;
            }
            Tok::Ident(word) if word == "fs" && n1 == Some(&Tok::PathSep) => {
                if let Some(Tok::Ident(name)) = n2 {
                    if FS_READS.contains(&name.as_str()) {
                        hit(format!("fs::{name}"));
                    }
                }
            }
            Tok::Ident(word) if word == "File" && n1 == Some(&Tok::PathSep) => {
                if let Some(Tok::Ident(name)) = n2 {
                    if name == "open" || name == "options" {
                        hit(format!("File::{name}"));
                    }
                }
            }
            Tok::Ident(word) if word == "OpenOptions" && n1 == Some(&Tok::PathSep) => {
                hit("OpenOptions::".to_owned());
            }
            Tok::Punct('.') if n1.is_some_and(|t| ident(t, "read_dir")) => {
                hit(".read_dir".to_owned());
            }
            Tok::Ident(word) if word == "fn" => {
                if let Some(Tok::Ident(name)) = n1 {
                    pending = Some((name.clone(), nesting));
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

/// The area's test code: every file declared under `#[cfg(test)]`, every file
/// such a file declares, and every `#![cfg(test)]` file. A declared file that
/// does not exist fails the scan, so a wrong resolution cannot pass silently.
pub(super) fn test_only_files(crate_root: &Path, files: &[PathBuf]) -> BTreeSet<PathBuf> {
    // The crate root's declarations too, for a top-level cube module declared
    // under #[cfg(test)] in src/lib.rs; lib.rs itself is not in the area.
    let scans: BTreeMap<PathBuf, FileScan> = files
        .iter()
        .cloned()
        .chain([crate_root.join("src").join("lib.rs")])
        .map(|file| {
            let scan = scan_source(&fs::read_to_string(&file).unwrap());
            (file, scan)
        })
        .collect();
    let mut test_only: BTreeSet<PathBuf> = scans
        .iter()
        .filter(|(_, scan)| scan.test_file)
        .map(|(file, _)| file.clone())
        .collect();
    loop {
        let before = test_only.len();
        for (file, scan) in &scans {
            for decl in &scan.modules {
                if decl.test_only || test_only.contains(file) {
                    let declared = module_file(crate_root, file, decl);
                    assert!(
                        declared.exists(),
                        "{} declares module {} at {}, which does not exist",
                        file.display(),
                        decl.name,
                        declared.display()
                    );
                    test_only.insert(declared);
                }
            }
        }
        if test_only.len() == before {
            return test_only;
        }
    }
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
        "the read plan's listing, names only (read_sets.py's _names_if_present): an absent folder lists none, \
         anything but a folder or a link to one is refused; each file named is then read by read_regular, \
         and each execution slot is checked by exec_slot_present before any probe through it",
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
    assert!(scan_source("#![cfg(test)]\nfn f() { fs::read(p); }\n").test_file);
}
