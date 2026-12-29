//! Capture named scopes during the normal Python or notebook check. Both parsers
//! own their ASTs, so retain scope ranges and tokens only until this file is matched.
use std::cell::RefCell;

use crate::diagnostic::{Diagnostic, fnv1a_64_update};
use ruff_python_ast::statement_visitor::{StatementVisitor, walk_stmt};
use ruff_python_ast::token::{Token, TokenIterWithContext, TokenKind, Tokens};
use ruff_python_ast::{ModModule, Stmt};
use ruff_python_semantic::{ScopeKind, SemanticModel};
use ruff_text_size::{Ranged, TextRange};
use rustc_hash::FxHashMap;

#[derive(Default, Clone, Copy)]
pub(super) enum Mode {
    #[default]
    Compare,
    Record,
    Historical(Historical),
}

#[derive(Clone, Copy)]
pub(crate) struct Historical {
    pub check_names: bool,
    pub citation: Option<usize>,
}

#[derive(Default)]
pub(super) struct Scopes {
    mode: Mode,
    named: Vec<(TextRange, String)>,
    tokens: Vec<Token>,
    canonical: FxHashMap<String, String>,
    policy_targets: FxHashMap<(&'static str, TextRange), String>,
}

thread_local! {
    // File checks are synchronous within a Rayon worker. A normal check leaves
    // this slot empty and allocates nothing, including for notebook cells.
    static CAPTURE: RefCell<Option<Scopes>> = const { RefCell::new(None) };
}

pub(crate) fn recording_snapshot() -> bool {
    CAPTURE.with_borrow(|slot| {
        slot.as_ref()
            .is_some_and(|s| matches!(s.mode, Mode::Record))
    })
}

pub(crate) fn historical() -> Option<Historical> {
    CAPTURE.with_borrow(|slot| match slot.as_ref()?.mode {
        Mode::Historical(check) => Some(check),
        _ => None,
    })
}

pub(super) fn with_scopes<T>(mode: Mode, check: impl FnOnce() -> T) -> (T, Scopes) {
    struct Restore(Option<Scopes>);
    impl Drop for Restore {
        fn drop(&mut self) {
            CAPTURE.set(self.0.take());
        }
    }
    let _restore = Restore(CAPTURE.replace(Some(Scopes {
        mode,
        ..Scopes::default()
    })));
    let result = check();
    (
        result,
        CAPTURE
            .take()
            .expect("scope capture stays active for one file"),
    )
}

// Several APIs or dependency chains can share an import range. Associate each diagnostic with
// its external name without making wording or replacement changes part of the hash.
pub(crate) fn capture_canonical(message: &str, external: &str) {
    CAPTURE.with_borrow_mut(|slot| {
        if let Some(scopes) = slot {
            scopes
                .canonical
                .insert(message.to_owned(), external.to_owned());
        }
    });
}

// Policy messages can be identical across targets, even in one file.
pub(crate) fn capture_policy_target(rule: &'static str, range: TextRange, target: &str) {
    CAPTURE.with_borrow_mut(|slot| {
        if let Some(scopes) = slot {
            scopes
                .policy_targets
                .insert((rule, range), target.to_owned());
        }
    });
}

pub(crate) fn capture_scopes(
    module: &ModModule,
    tokens: &Tokens,
    semantic: Option<&SemanticModel<'_>>,
) {
    let Some(mut scopes) = CAPTURE.take() else {
        return;
    };
    scopes.tokens.extend_from_slice(tokens);
    if let Some(model) = semantic {
        scopes
            .named
            .extend(model.scopes.iter().filter_map(|scope| match scope.kind {
                ScopeKind::Function(f) => Some((f.range(), f.name.to_string())),
                ScopeKind::Class(c) => Some((c.range(), c.name.to_string())),
                _ => None,
            }));
        scopes
            .named
            .sort_unstable_by_key(|(range, _)| range.start());
    } else {
        // Suppression-only checks don't build a semantic model.
        scopes.visit_body(&module.body);
    }
    CAPTURE.set(Some(scopes));
}

impl<'a> StatementVisitor<'a> for Scopes {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::FunctionDef(f) => self.named.push((f.range(), f.name.to_string())),
            Stmt::ClassDef(c) => self.named.push((c.range(), c.name.to_string())),
            _ => {}
        }
        walk_stmt(self, stmt);
    }
}

fn uses_draw_receiver(line: &[Token], source: &str) -> bool {
    let mut receiver = false;
    for token in line {
        if token.kind().is_trivia() || token.kind() == TokenKind::Rpar {
            continue;
        }
        if receiver && token.kind() == TokenKind::Dot {
            return true;
        }
        receiver = token.kind() == TokenKind::Identifier
            && matches!(
                &source[token.range()],
                "rng" | "generator" | "random_state" | "rs"
            );
    }
    false
}

impl Scopes {
    /// Hash token contents and boundaries, ignoring indentation changes but
    /// preserving whitespace inside literals. A diagnostic can start inside
    /// a token (e.g. a suppression), so clip to the diagnostic range.
    pub(super) fn snippet_hash(&self, d: &Diagnostic, source: &str) -> u64 {
        let start = self.tokens.partition_point(|t| t.end() <= d.range.start());
        let end = self.tokens.partition_point(|t| t.start() < d.range.end());
        let snippet = &self.tokens[start..end.max(start)];
        // A definition-level finding belongs to the named declaration.
        // Repeated blocks and element-wise loops depend on the actual body.
        let header = d.rule.id != "python/repeated-block"
            && matches!(
                snippet
                    .iter()
                    .map(Token::kind)
                    .find(|kind| *kind != TokenKind::Async),
                Some(TokenKind::Def | TokenKind::Class | TokenKind::At)
            );
        let snippet = if header {
            let mut context = TokenIterWithContext::new(snippet);
            let mut len = 0;
            while let Some(t) = context.next() {
                len += 1;
                if t.kind() == TokenKind::Colon && context.nesting() == 0 {
                    break;
                }
            }
            &snippet[..len]
        } else {
            snippet
        };
        // A random-draw loop is identified by its header and statements
        // using a draw receiver. Logging and other attributes are unrelated.
        let draws = d.rule.id == "numpy/random-draw-loop";
        let statements = snippet
            .split(|t| t.kind() == TokenKind::Newline)
            .enumerate()
            .filter(|(i, line)| !draws || *i == 0 || uses_draw_receiver(line, source));
        let mut hash = 0xcbf2_9ce4_8422_2325;
        for token in statements.flat_map(|(_, line)| line) {
            if matches!(
                token.kind(),
                TokenKind::Indent | TokenKind::Dedent | TokenKind::NonLogicalNewline
            ) || (token.kind() == TokenKind::Comment && token.start() > d.range.start())
            {
                // A suppression diagnostic can itself be inside a comment.
                continue;
            }
            let part = TextRange::new(
                token.start().max(d.range.start()),
                token.end().min(d.range.end()),
            );
            if !part.is_empty() {
                let text = &source[part];
                hash = if text.contains('\r') {
                    fnv1a_64_update(hash, text.replace("\r\n", "\n").as_bytes())
                } else {
                    fnv1a_64_update(hash, text.as_bytes())
                };
                hash = fnv1a_64_update(hash, &[0]);
            }
        }
        let target = if d.rule.pack == crate::registry::Pack::Policy {
            self.policy_targets
                .get(&(d.rule.id, d.range))
                .or_else(|| self.canonical.get(&d.message))
        } else if d.rule.id == crate::rules::python::canonical_api::RULE.id {
            self.canonical.get(&d.message)
        } else {
            None
        };
        if let Some(symbol) = target {
            hash = fnv1a_64_update(hash, symbol.as_bytes());
        }
        hash
    }

    /// Sweep the ordered scope boundaries once, alongside diagnostics in source order.
    pub(super) fn names(&self) -> impl FnMut(TextRange) -> String + '_ {
        let mut pending = self.named.iter().peekable();
        let mut stack: Vec<(TextRange, &str)> = Vec::new();
        move |range| {
            if range.is_empty() {
                return String::new();
            }
            while let Some((scope, name)) = pending.next_if(|(s, _)| s.start() <= range.start()) {
                while stack
                    .last()
                    .is_some_and(|(s, _)| !s.contains(scope.start()))
                {
                    stack.pop();
                }
                stack.push((*scope, name));
            }
            while stack
                .last()
                .is_some_and(|(s, _)| !s.contains(range.start()))
            {
                stack.pop();
            }
            let mut name = String::new();
            for (_, part) in &stack {
                if !name.is_empty() {
                    name.push('.');
                }
                name.push_str(part);
            }
            name
        }
    }
}
