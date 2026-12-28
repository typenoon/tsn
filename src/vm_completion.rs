//! The completion value of a node:vm script (src/vmscripts.rs): which of its statements store to `__tsn_cv`, the variable
//! the script's function returns. This is V8's rewriting (src/parsing/rewriter.cc, `Processor`), so the results are V8's
//! where V8 and the specification differ (`try { 1; var x = f() } catch {}` with a throwing f: V8 gives 1, ECMA-262
//! undefined). It walks the statements backwards: outside loops, switches and labelled blocks only the last statement
//! that has a value stores it; inside them each one that a `break` or `continue` may follow does. A statement that may end
//! without a value (an `if` without `else`, a loop) stores undefined first. A `finally` block that ends normally leaves
//! the value of its `try` as it is.
use tsrs_ast::{Kind, Node};
use tsrs_core::P;

pub const VALUE: &str = "__tsn_cv";
/// The value of the `try` while its `finally` block runs
const SAVED: &str = "__tsn_sv";

pub enum Store {
    /// the expression of this expression statement is the value
    Expression(P<Node>),
    /// undefined is the value before this statement (with its labels) runs
    UndefinedBefore(P<Node>),
    /// at the start of this block: undefined is the value
    UndefinedIn(P<Node>),
    /// this block keeps the value it started with, when it ends normally
    Keep(P<Node>),
}

/// The statement that saves the value at the start of a `Keep` block, and the one that restores it at its end.
pub fn keep() -> (String, String) {
    (format!("let {SAVED} = {VALUE};"), format!(";{VALUE} = {SAVED};"))
}

#[derive(Default)]
struct Processor {
    /// the statements after this point always store a value
    is_set: bool,
    /// a `break` or `continue` may leave the statements here early
    breakable: bool,
    stores: Vec<Store>,
}

/// The stores of a script's statements, without its directive prologue (its last directive is the initial value).
pub fn stores(statements: &[P<Node>]) -> Vec<Store> {
    let mut p = Processor::default();
    p.list(statements);
    p.stores
}

impl Processor {
    fn list(&mut self, statements: &[P<Node>]) {
        for &s in statements.iter().rev() {
            if self.is_set && !self.breakable {
                break;
            }
            self.visit(s, s, &[]);
        }
    }

    fn breakable(&mut self, breakable: bool, f: impl FnOnce(&mut Self)) {
        let outer = self.breakable;
        self.breakable |= breakable;
        f(self);
        self.breakable = outer;
    }

    /// n is always followed by a value: its own, or (`!sets`) undefined, stored before it.
    fn done(&mut self, outer: P<Node>, sets: bool) {
        if !sets {
            self.stores.push(Store::UndefinedBefore(outer));
        }
        self.is_set = true;
    }

    /// `outer`: n with its labels, which are `labels`
    fn visit(&mut self, n: P<Node>, outer: P<Node>, labels: &[&str]) {
        match n.kind() {
            Kind::ExpressionStatement => {
                if !self.is_set {
                    self.stores.push(Store::Expression(n));
                    self.is_set = true;
                }
            }
            // an expression statement in V8: it never gives a value
            Kind::ThrowStatement => self.is_set = true,
            Kind::LabeledStatement => {
                let l = n.as_labeled_statement();
                let labels: Vec<&str> = labels.iter().copied().chain([l.label.text()]).collect();
                self.visit(l.statement, outer, &labels);
            }
            Kind::Block => self.breakable(!labels.is_empty(), |p| p.list(n.statements())),
            Kind::IfStatement => {
                let i = n.as_if_statement();
                let after = self.is_set;
                self.visit(i.then_statement, i.then_statement, labels);
                let then = std::mem::replace(&mut self.is_set, after);
                if let Some(e) = i.else_statement {
                    self.visit(e, e, labels);
                }
                self.done(outer, then && self.is_set);
            }
            Kind::DoStatement | Kind::WhileStatement | Kind::ForStatement | Kind::ForInStatement | Kind::ForOfStatement => {
                let body = n.statement();
                self.breakable(true, |p| p.visit(body, body, &[]));
                self.done(outer, false);
            }
            Kind::SwitchStatement => {
                self.breakable(true, |p| {
                    for c in n.as_switch_statement().case_block.as_case_block().clauses.nodes().iter().rev() {
                        p.list(c.as_case_or_default_clause().statements.nodes());
                    }
                });
                self.done(outer, false);
            }
            Kind::TryStatement => self.breakable(!labels.is_empty(), |p| p.try_statement(n, outer)),
            // `l: break l;` is an empty statement
            Kind::BreakStatement if n.as_break_statement().label().is_some_and(|l| labels.contains(&l.text())) => {}
            Kind::BreakStatement | Kind::ContinueStatement => self.is_set = false,
            // declarations (`var` too), empty and debugger statements have no value
            _ => {}
        }
    }

    fn try_statement(&mut self, n: P<Node>, outer: P<Node>) {
        let t = n.as_try_statement();
        if let Some(f) = t.finally_block {
            if self.breakable {
                // only a value before a `break` or `continue` of the finally block counts
                self.is_set = true;
                self.visit(f, f, &[]);
                // (a block that never ends normally has nothing to restore)
                let leaves = matches!(f.statements().last().map(|s| s.kind()), Some(Kind::BreakStatement | Kind::ContinueStatement | Kind::ThrowStatement));
                if !self.is_set {
                    self.stores.push(Store::UndefinedIn(f));
                } else if !leaves {
                    self.stores.push(Store::Keep(f));
                }
                self.is_set = false;
            }
        }
        let after = self.is_set;
        self.visit(t.try_block, t.try_block, &[]);
        let Some(c) = t.catch_clause else { return self.done(outer, self.is_set) };
        let tried = std::mem::replace(&mut self.is_set, after);
        let block = c.as_catch_clause().block;
        self.visit(block, block, &[]);
        self.done(outer, tried && self.is_set);
    }
}
