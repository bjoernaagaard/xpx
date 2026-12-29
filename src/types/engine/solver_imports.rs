//! Lexer-only reachability filter. A candidate is not a resolved import:
//! only ty can establish the actual producer and result type.
use ruff_db::system::{System, SystemPath, SystemPathBuf};
use ruff_python_ast::token::TokenKind;
use ruff_python_parser::Mode;
use rustc_hash::FxHashSet;
use unicode_normalization::UnicodeNormalization;

use super::{SolverCandidate, Target, imports};
use crate::registry::{Pack, PackSet};

type Hint<'a> = (TokenKind, &'a str);

pub(super) fn may_reach_scipy(target: &Target, solver: &SolverCandidate<'_>) -> bool {
    let roots = target.source_roots();
    let mut pending = Vec::new();
    let mut seen = FxHashSet::default();
    let mut scipy = PackSet::default();
    scipy.insert(Pack::Scipy);

    enqueue(target, &target.path, &roots, &solver.imports, &mut pending);
    while let Some(file) = pending.pop() {
        if !target.system.is_file(&file) || !seen.insert(file.to_path_buf()) {
            continue;
        }
        let Ok(text) = target.system.read_to_string(&file) else {
            // An unreadable import is not proof that the project is cold.
            return true;
        };
        let mut hints = SolverCandidate::default();
        if imports(&text, Mode::Module, scipy, &mut hints) {
            return true;
        }
        enqueue(target, &file, &roots, &hints.imports, &mut pending);
    }
    false
}

fn enqueue(
    target: &Target,
    path: &SystemPath,
    roots: &[SystemPathBuf],
    tokens: &[Hint<'_>],
    pending: &mut Vec<SystemPathBuf>,
) {
    let Some(dir) = path.parent() else { return };
    let local = |d: &&SystemPath| roots.iter().any(|root| d.starts_with(root));
    for statement in tokens.split(|(kind, _)| *kind == TokenKind::Newline) {
        let Some(import) = statement
            .iter()
            .position(|(kind, _)| *kind == TokenKind::Import)
        else {
            continue; // yield from or raise ... from
        };
        let module = &statement[..import];
        let members = &statement[import + 1..];
        let level: usize = module
            .iter()
            .skip(1)
            .take_while(|(kind, _)| matches!(kind, TokenKind::Dot | TokenKind::Ellipsis))
            .map(|(_, text)| text.len())
            .sum();
        if level > 0 {
            if let Some(parent) = dir.ancestors().take_while(local).nth(level - 1) {
                pending.push(parent.join("__init__.py"));
                candidates(target, parent, module, members, pending);
            }
        } else {
            // Include sibling imports below first-party roots as well as root imports.
            for base in dir
                .ancestors()
                .take_while(local)
                .filter(|dir| !roots.iter().any(|root| root.as_path() == *dir))
                .chain(roots.iter().map(SystemPathBuf::as_path))
            {
                candidates(target, base, module, members, pending);
            }
        }
    }
}

// A dotted name can import each parent package. A from-import member may
// itself be a submodule. Only identifiers can contribute path components.
fn candidates(
    target: &Target,
    root: &SystemPath,
    module: &[Hint<'_>],
    members: &[Hint<'_>],
    pending: &mut Vec<SystemPathBuf>,
) {
    let mut prefixes = |base: &SystemPath, parts: &[Hint<'_>]| {
        let mut path = base.to_path_buf();
        for &(kind, text) in parts {
            if kind == TokenKind::As {
                break;
            }
            if kind != TokenKind::Identifier && !kind.is_soft_keyword() {
                continue;
            }
            if text.is_ascii() {
                path.push(text);
            } else {
                path.push(text.nfkc().collect::<String>());
            }
            pending.extend([path.with_extension("py"), path.with_extension("pyi")]);
            if !target.system.is_directory(&path) {
                return None;
            }
            pending.extend([path.join("__init__.py"), path.join("__init__.pyi")]);
        }
        Some(path)
    };
    let Some(base) = prefixes(root, module) else {
        return;
    };
    for member in members.split(|(kind, _)| *kind == TokenKind::Comma) {
        prefixes(&base, member);
    }
}
