//! HIR lowering of classes (docs/REPORT-v2syn.md §1): ClassDefinitionEvaluation becomes a block of class operations
//! (`EK::Class`), `this` is a binding resolved per scope (functions, instance field initializers = the constructor, static
//! initializers = the class constructor F), `super` goes through a hidden per-class variable holding F.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum MethodKind {
    Method,
    Getter,
    Setter,
}

#[derive(Clone, Debug)]
pub enum SuperArgs {
    Direct { args: Vec<HExpr>, spread: bool },
    /// Always ConstructApply. A fixed-arity super Construct in predict_class::construct
    /// models the current frame's receiver as the instance, which is invalid in an arrow.
    Arrow { args: Box<HExpr>, trailing_spread: Option<Box<HExpr>>, new_target: Var },
}

/// Class operations (MIR: `Op::Class`).
#[derive(Clone, Debug)]
pub enum ClassEK {
    /// create F (the constructor function, [[Construct]] = ctor) and F.prototype; parent: `extends` value (None: base class)
    Make { ctor: Box<HFunc>, parent: Option<Box<HExpr>> },
    /// define a method / accessor half on target (non-enumerable for classes)
    DefineMethod { target: Box<HExpr>, key: Key, f: Box<HExpr>, kind: MethodKind, enumerable: bool },
    /// CreateDataPropertyOrThrow (class fields)
    DefineField { target: Box<HExpr>, key: Key, v: Box<HExpr> },
    /// `super(args)` in a derived constructor: construct the parent of `cls` with new.target, bind `this_var`, then run
    /// the instance field initializers `init`; value = this
    SuperCall { cls: Box<HExpr>, args: SuperArgs, this_var: Var, init: Vec<HStmt> },
    /// `super.k` = [[Get]](home.[[GetPrototypeOf]](), k, receiver)
    GetSuper { home: Box<HExpr>, key: Key, recv: Box<HExpr> },
    /// `super.k(args)`
    CallSuper { home: Box<HExpr>, key: Key, recv: Box<HExpr>, args: Vec<HExpr>, spread: bool },
    /// a read of `this` in a derived constructor: ReferenceError before super()
    CheckThis(Box<HExpr>),
    /// the result of a derived constructor's `return v` (this = the binding)
    DerivedResult(Box<HExpr>, Box<HExpr>),
    /// the uninitialized `this` binding of a derived constructor
    Hole,
    /// a new private name (one per class evaluation and `#x`); the string is its description
    NewPrivateName(String),
    /// `o.#x`
    PrivGet { o: Box<HExpr>, name: Box<HExpr> },
    /// PrivateFieldAdd / PrivateMethodOrAccessorAdd (a method: non-writable)
    PrivAdd { o: Box<HExpr>, name: Box<HExpr>, v: Box<HExpr>, method: bool },
    /// a private accessor pair (getter / setter or undefined)
    PrivAddAccessor { o: Box<HExpr>, name: Box<HExpr>, get: Box<HExpr>, set: Box<HExpr> },
    /// `#x in o`
    PrivHas { o: Box<HExpr>, name: Box<HExpr> },
    /// `o.#m(args)`
    /// `method`: when `#m` names a private method, the hidden variable holding its closure (the value the brand check
    /// returns: private methods cannot be written), so the call's target is that closure
    CallPriv { o: Box<HExpr>, name: Box<HExpr>, args: Vec<HExpr>, spread: bool, method: Option<Box<HExpr>> },
}

/// Where `this` at a node comes from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ThisScope {
    Module,
    /// a non-arrow function (methods, accessors, constructors included)
    Func(P<Node>),
    /// an instance field initializer of the class: runs in the constructor
    Instance(P<Node>),
    /// a static field initializer / static block of the class: this = F
    Static(P<Node>),
}

/// The scope of `this` at n, and whether an arrow function lies in between.
pub fn this_scope(n: P<Node>) -> (ThisScope, bool) {
    let mut arrow = false;
    let mut cur = n;
    while let Some(p) = cur.parent() {
        match p.kind() {
            Kind::ArrowFunction => arrow = true,
            // a member's (computed) name is evaluated outside the member
            k if is_fn(k) && p.name() != Some(cur) => return (ThisScope::Func(p), arrow),
            Kind::PropertyDeclaration if p.initializer() == Some(cur) => {
                let c = p.parent().unwrap();
                return (if tsrs_ast::has_static_modifier(p) { ThisScope::Static(c) } else { ThisScope::Instance(c) }, arrow);
            }
            Kind::ClassStaticBlockDeclaration => return (ThisScope::Static(p.parent().unwrap()), arrow),
            _ => {}
        }
        cur = p;
    }
    (ThisScope::Module, arrow)
}

fn hidden(file: &str, n: P<Node>, tag: &[u8]) -> DeclId {
    let mut h = crate::driver::Fnv::new();
    h.field(crate::hir::id_file(file).as_bytes()).field(&crate::hir::identity::key(n).to_le_bytes()).field(tag);
    DeclId(u64::from_str_radix(&h.hex()[..16], 16).unwrap_or(0))
}

/// The hidden variable holding a class's constructor F (home of `super`, `this` of static initializers).
pub fn class_fid(file: &str, c: P<Node>) -> DeclId {
    hidden(file, c, b"<class F>")
}

pub fn ctor_node(c: P<Node>) -> Option<P<Node>> {
    c.members().iter().copied().find(|m| m.kind() == Kind::Constructor && m.body().is_some())
}

pub fn is_derived(c: P<Node>) -> bool {
    tsrs_ast::get_class_extends_heritage_element(c).is_some()
}

/// The constructor of a class: (function identity, its this binding); synthesized ones are named after the class.
pub fn ctor_ids(file: &str, c: P<Node>) -> (DeclId, DeclId) {
    match ctor_node(c) {
        Some(k) => (decl_id(file, k), this_id(file, k)),
        None => (hidden(file, c, b"<ctor>"), hidden(file, c, b"<ctor this>")),
    }
}

/// A derived class's explicit constructor: its `this` is a variable bound by super().
pub fn is_derived_ctor(f: P<Node>) -> bool {
    f.kind() == Kind::Constructor && f.parent().is_some_and(is_derived)
}

fn target_id(file: &str, k: P<Node>) -> DeclId {
    hidden(file, k, b"<new.target>")
}

/// The class whose `super` a node uses, and whether the home object is F (static) or F.prototype.
fn super_home(n: P<Node>) -> Option<(P<Node>, bool)> {
    match this_scope(n).0 {
        ThisScope::Func(f) if matches!(f.kind(), Kind::MethodDeclaration | Kind::GetAccessor | Kind::SetAccessor | Kind::Constructor) => {
            let c = f.parent()?;
            if !matches!(c.kind(), Kind::ClassDeclaration | Kind::ClassExpression) {
                return None;
            }
            Some((c, tsrs_ast::has_static_modifier(f)))
        }
        ThisScope::Instance(c) => Some((c, false)),
        ThisScope::Static(c) => Some((c, true)),
        _ => None,
    }
}

/// The object literal whose method / accessor a `super` at n is in (its home object is the literal's object).
fn super_home_literal(n: P<Node>) -> Option<P<Node>> {
    match this_scope(n).0 {
        ThisScope::Func(f) if matches!(f.kind(), Kind::MethodDeclaration | Kind::GetAccessor | Kind::SetAccessor) => f.parent().filter(|o| o.kind() == Kind::ObjectLiteralExpression),
        _ => None,
    }
}

/// The hidden variable holding an object literal's object, the home of `super` in its methods (one cell per evaluation).
pub fn literal_home_id(file: &str, o: P<Node>) -> DeclId {
    hidden(file, o, b"<literal home>")
}

/// An object literal one of whose methods / accessors uses `super` (directly or in an arrow function).
pub fn literal_uses_super(o: P<Node>) -> bool {
    fn walk(n: P<Node>, o: P<Node>) -> bool {
        if n.kind() == Kind::SuperKeyword {
            return super_home_literal(n) == Some(o);
        }
        let mut found = false;
        n.for_each_child(&mut |c| {
            found = found || walk(c, o);
            found
        });
        found
    }
    o.as_object_literal_expression().properties.nodes().iter().any(|&p| matches!(p.kind(), Kind::MethodDeclaration | Kind::GetAccessor | Kind::SetAccessor) && walk(p, o))
}

/// The class that declares the private name `name` visible at n.
fn priv_class(n: P<Node>, name: &str) -> Option<P<Node>> {
    let mut cur = n.parent();
    while let Some(c) = cur {
        if matches!(c.kind(), Kind::ClassDeclaration | Kind::ClassExpression)
            && c.members().iter().any(|m| m.name().is_some_and(|x| x.kind() == Kind::PrivateIdentifier && x.text() == name))
        {
            return Some(c);
        }
        cur = c.parent();
    }
    None
}

/// The hidden variable holding a class's private name `#x`.
pub fn priv_id(file: &str, c: P<Node>, name: &str) -> DeclId {
    hidden(file, c, format!("<priv {name}>").as_bytes())
}
/// The hidden variable holding the closure of a private method / getter / setter of the class.
fn priv_fn_id(file: &str, c: P<Node>, name: &str, kind: MethodKind) -> DeclId {
    hidden(file, c, format!("<priv fn {name} {kind:?}>").as_bytes())
}

/// A field whose computed name is evaluated at class definition time (not a literal).
fn computed_field(m: P<Node>) -> bool {
    m.kind() == Kind::PropertyDeclaration
        && m.name().is_some_and(|n| n.kind() == Kind::ComputedPropertyName && !n.expression().is_some_and(|e| matches!(e.kind(), Kind::StringLiteral | Kind::NumericLiteral | Kind::NoSubstitutionTemplateLiteral)))
}
/// The hidden variable holding the key of a computed-name field.
fn field_key_id(file: &str, m: P<Node>) -> DeclId {
    hidden(file, m, b"<field key>")
}

fn is_param_prop(p: P<Node>) -> bool {
    tsrs_ast::get_combined_modifier_flags(p).intersects(tsrs_ast::ModifierFlags::ParameterPropertyModifier)
}

/// The parameters of c's constructor that are parameter properties (`constructor(public w: number)`).
fn param_props(c: P<Node>) -> Vec<P<Node>> {
    ctor_node(c).map(|k| k.parameters().iter().copied().filter(|&p| is_param_prop(p)).collect()).unwrap_or_default()
}

fn member_kind(m: P<Node>) -> Option<MethodKind> {
    match m.kind() {
        Kind::MethodDeclaration => Some(MethodKind::Method),
        Kind::GetAccessor => Some(MethodKind::Getter),
        Kind::SetAccessor => Some(MethodKind::Setter),
        _ => None,
    }
}

/// The private methods / accessors of a class with a body (static or not): (member, name, kind)
fn priv_methods(c: P<Node>, stat: bool) -> Vec<(P<Node>, String, MethodKind)> {
    c.members()
        .iter()
        .copied()
        .filter(|m| m.body().is_some() && tsrs_ast::has_static_modifier(*m) == stat && m.name().is_some_and(|x| x.kind() == Kind::PrivateIdentifier))
        .filter_map(|m| member_kind(m).map(|k| (m, m.name().unwrap().text().to_string(), k)))
        .collect()
}

/// `#name` of class c is a private method (not a field or an accessor)
fn priv_is_method(c: P<Node>, name: &str) -> bool {
    c.members().iter().any(|m| m.kind() == Kind::MethodDeclaration && m.body().is_some() && m.name().is_some_and(|x| x.kind() == Kind::PrivateIdentifier && x.text() == name))
}

fn owner_of_class(file: &str, c: P<Node>) -> DeclId {
    match tsrs_ast::get_containing_function(c) {
        Some(f) => decl_id(file, f),
        None => init_id(file),
    }
}

fn mk(k: EK) -> HExpr {
    HExpr { k, ty: HTy::Other }
}

impl Lower<'_> {
    /// Record that the functions above `owner` on the stack use `did` (a cell of `owner`).
    pub(super) fn capture(&mut self, owner: DeclId, did: DeclId, stack: &[DeclId]) {
        if let Some(pos) = stack.iter().position(|&f| f == owner)
            && pos + 1 < stack.len()
        {
            self.captured.insert(did);
            for &f in &stack[pos + 1..] {
                let v = self.fn_captures.entry(f).or_default();
                if !v.contains(&did) {
                    v.push(did);
                }
            }
        }
    }

    /// An arrow's own call frame has no new.target. Both super() and an explicit
    /// new.target use the one from the lexically enclosing derived constructor.
    pub(super) fn new_target_expr(&self, n: P<Node>) -> Res<EK> {
        match this_scope(n) {
            (ThisScope::Func(k), true) if is_derived_ctor(k) => Ok(EK::Read(Var::Cell(target_id(self.file.file_name(), k)))),
            _ if this_owner(n) != tsrs_ast::get_containing_function(n) => self.err(n, "new.target inside an arrow function"),
            _ => Ok(EK::NewTarget),
        }
    }

    /// Capture scan of `this` / `super` / private names at n (see scan_captures).
    pub(super) fn scan_this(&mut self, n: P<Node>, stack: &mut Vec<DeclId>) {
        let file = self.file.file_name().to_string();
        if n.kind() == Kind::MetaProperty && n.as_meta_property().keyword_token == Kind::NewKeyword
            && let (ThisScope::Func(k), true) = this_scope(n)
            && is_derived_ctor(k)
        {
            self.capture(self.decl(k), target_id(&file, k), stack);
        }
        if n.kind() == Kind::PrivateIdentifier
            && let Some(c) = priv_class(n, n.text())
        {
            self.capture(owner_of_class(&file, c), priv_id(&file, c, n.text()), stack);
            if priv_is_method(c, n.text()) {
                // a call `o.#m()` reads the method's closure (priv_call)
                self.capture(owner_of_class(&file, c), priv_fn_id(&file, c, n.text(), MethodKind::Method), stack);
            }
        }
        if matches!(n.kind(), Kind::ClassDeclaration | Kind::ClassExpression) {
            // the constructor adds the instance private methods: it uses their names and closures
            let owner = owner_of_class(&file, n);
            stack.push(ctor_ids(&file, n).0);
            for (_, name, kind) in priv_methods(n, false) {
                self.capture(owner, priv_id(&file, n, &name), stack);
                self.capture(owner, priv_fn_id(&file, n, &name, kind), stack);
            }
            for f in instance_fields(n) {
                if computed_field(f) {
                    self.capture(owner, field_key_id(&file, f), stack);
                }
            }
            stack.pop();
        }
        if n.kind() == Kind::ThisKeyword {
            let (scope, arrow) = this_scope(n);
            let (owner, tid) = match scope {
                ThisScope::Module => return,
                ThisScope::Func(f) => (decl_id(&file, f), this_id(&file, f)),
                ThisScope::Instance(c) => ctor_ids(&file, c),
                ThisScope::Static(c) => (owner_of_class(&file, c), class_fid(&file, c)),
            };
            if arrow || matches!(scope, ThisScope::Static(_)) {
                self.capture(owner, tid, stack);
            }
        }
        if n.kind() == Kind::SuperKeyword
            && let Some(o) = super_home_literal(n)
        {
            let owner = match tsrs_ast::get_containing_function(o) {
                Some(f) => decl_id(&file, f),
                None => init_id(&file),
            };
            self.capture(owner, literal_home_id(&file, o), stack);
            let (scope, arrow) = this_scope(n);
            if arrow && let ThisScope::Func(f) = scope {
                self.capture(decl_id(&file, f), this_id(&file, f), stack);
            }
        }
        if n.kind() == Kind::SuperKeyword
            && let Some((c, _)) = super_home(n)
        {
            self.capture(owner_of_class(&file, c), class_fid(&file, c), stack);
            // super.x reads this as the receiver
            let (scope, arrow) = this_scope(n);
            if arrow && let ThisScope::Func(f) = scope {
                self.capture(decl_id(&file, f), this_id(&file, f), stack);
                if is_derived_ctor(f) && n.parent().is_some_and(|p| p.kind() == Kind::CallExpression && p.as_call_expression().expression == n) {
                    let ctor = self.decl(f);
                    self.capture(ctor, target_id(&file, f), stack);
                    for p in param_props(c) {
                        self.capture(ctor, self.decl(p), stack);
                    }
                    if (!instance_fields(c).is_empty() || !priv_methods(c, false).is_empty())
                        && let Some(i) = stack.iter().position(|&id| id == ctor)
                    {
                        self.super_inits.push(stack[i..].to_vec());
                    }
                }
            }
        }
    }

    /// `this` at n.
    pub(super) fn this_expr(&mut self, n: P<Node>) -> Res<EK> {
        let file = self.file.file_name().to_string();
        let (scope, arrow) = this_scope(n);
        let vm = self.vm_this(n);
        if let Some((f, true)) = vm {
            let ctx = self.vm_ctx(f).k; // a node:vm script's own code (hir_vm.rs)
            return Ok(self.vm_global_object(n, f, ctx));
        }
        let this = match scope {
            // module level: undefined (ESM); the initial module.exports (CommonJS, hir_cjs.rs)
            ThisScope::Module => self.cjs_this().unwrap_or(EK::Undef),
            ThisScope::Func(f) if is_derived_ctor(f) => EK::Class(ClassEK::CheckThis(Box::new(mk(EK::Read(self.var_of(this_id(&file, f))))))),
            ThisScope::Func(_) if !arrow => EK::This,
            ThisScope::Func(f) => EK::Read(Var::Cell(this_id(&file, f))),
            ThisScope::Instance(c) => match ctor_node(c) {
                Some(k) if is_derived(c) => EK::Read(self.var_of(this_id(&file, k))),
                _ if !arrow => EK::This,
                _ => EK::Read(Var::Cell(ctor_ids(&file, c).1)),
            },
            ThisScope::Static(c) => EK::Read(self.var_of(class_fid(&file, c))),
        };
        Ok(match vm {
            Some((f, _)) => self.vm_sloppy_this(f, this),
            None => this,
        })
    }

    /// The private name `#x` at n (a PrivateIdentifier).
    pub(super) fn priv_name(&mut self, n: P<Node>) -> Res<HExpr> {
        let Some(c) = priv_class(n, n.text()) else { return self.err(n, "undeclared private name") };
        Ok(mk(EK::Read(self.var_of(priv_id(self.file.file_name(), c, n.text())))))
    }

    /// `o.#x`
    pub(super) fn priv_get(&mut self, n: P<Node>) -> Res<EK> {
        let pa = n.as_property_access_expression();
        let o = self.expr(pa.expression)?;
        let name = self.priv_name(pa.name)?;
        Ok(EK::Class(ClassEK::PrivGet { o: Box::new(o), name: Box::new(name) }))
    }

    /// `o.#m(args)`
    pub(super) fn priv_call(&mut self, callee: P<Node>, args: &[P<Node>]) -> Res<EK> {
        let pa = callee.as_property_access_expression();
        let o = self.expr(pa.expression)?;
        let name = self.priv_name(pa.name)?;
        let file = self.file.file_name().to_string();
        let method = priv_class(pa.name, pa.name.text())
            .filter(|&c| priv_is_method(c, pa.name.text()))
            .map(|c| Box::new(mk(EK::Read(self.var_of(priv_fn_id(&file, c, pa.name.text(), MethodKind::Method))))));
        let (a, spread) = self.call_args(args)?;
        Ok(EK::Class(ClassEK::CallPriv { o: Box::new(o), name: Box::new(name), args: a, spread, method }))
    }

    /// The home object of `super` at n: F.prototype, or F for static members.
    fn super_home_expr(&mut self, n: P<Node>) -> Res<HExpr> {
        if let Some(o) = super_home_literal(n) {
            return Ok(mk(EK::Read(self.var_of(literal_home_id(self.file.file_name(), o)))));
        }
        let Some((c, stat)) = super_home(n) else { return self.err(n, "super outside a class member") };
        let f = mk(EK::Read(self.var_of(class_fid(self.file.file_name(), c))));
        Ok(if stat { f } else { mk(EK::Get(Box::new(f), Key::Name("prototype".into()))) })
    }

    /// `super.k` / `super[k]`
    pub(super) fn super_get(&mut self, n: P<Node>) -> Res<EK> {
        let home = self.super_home_expr(n)?;
        let key = self.super_key(n)?;
        let recv = mk(self.this_expr(n)?);
        Ok(EK::Class(ClassEK::GetSuper { home: Box::new(home), key, recv: Box::new(recv) }))
    }

    fn super_key(&mut self, n: P<Node>) -> Res<Key> {
        Ok(if n.kind() == Kind::PropertyAccessExpression {
            Key::Name(n.as_property_access_expression().name.text().to_string())
        } else {
            Key::Expr(Box::new(self.expr(n.as_element_access_expression().argument_expression)?))
        })
    }

    /// `super.k = v` and friends: the place (home, key, receiver)
    pub(super) fn super_place(&mut self, n: P<Node>) -> Res<Place> {
        let recv = mk(self.this_expr(n)?);
        let home = self.super_home_expr(n)?;
        let key = self.super_key(n)?;
        Ok(Place::Super(Box::new(home), key, Box::new(recv)))
    }

    /// `super.k(args)`
    pub(super) fn super_call_method(&mut self, callee: P<Node>, args: &[P<Node>]) -> Res<EK> {
        let recv = mk(self.this_expr(callee)?);
        let home = self.super_home_expr(callee)?;
        let key = self.super_key(callee)?;
        let (a, spread) = self.call_args(args)?;
        Ok(EK::Class(ClassEK::CallSuper { home: Box::new(home), key, recv: Box::new(recv), args: a, spread }))
    }

    /// `super(args)` in a derived constructor
    pub(super) fn super_call(&mut self, n: P<Node>, args: &[P<Node>]) -> Res<EK> {
        let file = self.file.file_name().to_string();
        let (scope, arrow) = this_scope(n);
        let ThisScope::Func(k) = scope else { return self.err(n, "super() here") };
        if !is_derived_ctor(k) {
            return self.err(n, "super() outside the derived constructor body");
        }
        let c = k.parent().unwrap();
        let fields = instance_fields(c);
        if fields.iter().any(|f| f.initializer().is_some_and(contains_fn)) && has_multiple_super_calls(k) {
            return self.err(n, "several super() calls with function-valued field initializers");
        }
        let args = if arrow {
            // Node 24 evaluates argument expressions before looking up the parent.
            // Only a sole, trailing spread is iterated *after* that lookup.
            let (prefix, tail) = match args.split_last() {
                Some((last, prefix)) if last.kind() == Kind::SpreadElement && !prefix.iter().any(|a| a.kind() == Kind::SpreadElement) =>
                    (prefix, Some(last.as_spread_element().expression)),
                _ => (args, None),
            };
            let args = Box::new(mk(self.array_literal(prefix)?));
            let trailing_spread = tail.map(|e| self.expr(e).map(Box::new)).transpose()?;
            SuperArgs::Arrow { args, trailing_spread, new_target: Var::Cell(target_id(&file, k)) }
        } else {
            let (args, spread) = self.call_args(args)?;
            SuperArgs::Direct { args, spread }
        };
        let this_var = self.var_of(this_id(&file, k));
        let mut init = self.instance_init(c, mk(EK::Read(this_var)))?;
        init.extend(self.param_prop_sets(c, mk(EK::Read(this_var))));
        let cls = mk(EK::Read(self.var_of(class_fid(&file, c))));
        Ok(EK::Class(ClassEK::SuperCall { cls: Box::new(cls), args, this_var, init }))
    }

    /// `return e` in a derived constructor
    pub(super) fn derived_return(&mut self, f: P<Node>, e: Option<HExpr>) -> HExpr {
        let t = mk(EK::Read(self.var_of(this_id(self.file.file_name(), f))));
        mk(EK::Class(ClassEK::DerivedResult(Box::new(e.unwrap_or(mk(EK::Undef))), Box::new(t))))
    }

    /// PrivateMethodOrAccessorAdd of the class's private methods (static or instance ones) to `this`.
    fn priv_method_adds(&mut self, c: P<Node>, stat: bool, this: &HExpr) -> Vec<HStmt> {
        let file = self.file.file_name().to_string();
        let ms = priv_methods(c, stat);
        let mut out = Vec::new();
        let mut done: Vec<String> = Vec::new();
        for (_, name, kind) in &ms {
            if done.contains(name) {
                continue;
            }
            done.push(name.clone());
            let pn = mk(EK::Read(self.var_of(priv_id(&file, c, name))));
            let fnv = |l: &Self, k: MethodKind| -> HExpr {
                if ms.iter().any(|(_, n2, k2)| n2 == name && *k2 == k) { mk(EK::Read(l.var_of(priv_fn_id(&file, c, name, k)))) } else { mk(EK::Undef) }
            };
            let e = if *kind == MethodKind::Method {
                ClassEK::PrivAdd { o: Box::new(this.clone()), name: Box::new(pn), v: Box::new(fnv(self, MethodKind::Method)), method: true }
            } else {
                ClassEK::PrivAddAccessor { o: Box::new(this.clone()), name: Box::new(pn), get: Box::new(fnv(self, MethodKind::Getter)), set: Box::new(fnv(self, MethodKind::Setter)) }
            };
            out.push(HStmt::Expr(mk(EK::Class(e))));
        }
        out
    }

    /// InitializeInstanceElements: private methods, then the fields in order (parameter properties first, as the fields
    /// TypeScript declares for them with useDefineForClassFields).
    fn instance_init(&mut self, c: P<Node>, this: HExpr) -> Res<Vec<HStmt>> {
        let mut out = self.priv_method_adds(c, false, &this);
        for p in param_props(c) {
            let key = Key::Name(p.name().unwrap().text().to_string());
            out.push(HStmt::Expr(mk(EK::Class(ClassEK::DefineField { target: Box::new(this.clone()), key, v: Box::new(mk(EK::Undef)) }))));
        }
        let fields = instance_fields(c);
        out.extend(self.field_inits(&fields, this)?);
        Ok(out)
    }

    /// `this.w = w` for each parameter property: first in the constructor body, after super() in a derived class.
    fn param_prop_sets(&mut self, c: P<Node>, this: HExpr) -> Vec<HStmt> {
        let mut out = Vec::new();
        for p in param_props(c) {
            let key = Key::Name(p.name().unwrap().text().to_string());
            let v = mk(EK::Read(self.var_of(self.decl(p))));
            out.push(HStmt::Expr(mk(EK::Assign(Place::Prop(Box::new(this.clone()), key), None, Box::new(v)))));
        }
        out
    }

    fn field_inits(&mut self, fields: &[P<Node>], this: HExpr) -> Res<Vec<HStmt>> {
        let mut out = Vec::new();
        for &p in fields {
            let name = p.name().unwrap();
            // `["k"] = v` / `[1] = v`: a literal key (other computed field names are evaluated at class definition time)
            let lit = name.kind() == Kind::ComputedPropertyName
                && name.expression().is_some_and(|e| matches!(e.kind(), Kind::StringLiteral | Kind::NumericLiteral | Kind::NoSubstitutionTemplateLiteral));
            if name.kind() == Kind::ComputedPropertyName && !lit {
                // the key was evaluated (ToPropertyKey) when the class was defined
                let key = Key::Expr(Box::new(mk(EK::Read(self.var_of(field_key_id(self.file.file_name(), p))))));
                let v = match p.initializer() {
                    Some(i) => self.expr(i)?,
                    None => mk(EK::Undef),
                };
                out.push(HStmt::Expr(mk(EK::Class(ClassEK::DefineField { target: Box::new(this.clone()), key, v: Box::new(v) }))));
                continue;
            }
            let name = if lit { name.expression().unwrap() } else { name };
            if name.kind() == Kind::PrivateIdentifier {
                let pn = self.priv_name(name)?;
                let v = match p.initializer() {
                    Some(i) => self.expr_named(i, name.text())?,
                    None => mk(EK::Undef),
                };
                out.push(HStmt::Expr(mk(EK::Class(ClassEK::PrivAdd { o: Box::new(this.clone()), name: Box::new(pn), v: Box::new(v), method: false }))));
                continue;
            }
            let key = self.prop_key(name)?;
            let v = match (p.initializer(), &key) {
                (Some(i), Key::Name(nm)) => self.expr_named(i, &nm.clone())?,
                (Some(i), _) => self.expr(i)?,
                (None, _) => mk(EK::Undef),
            };
            out.push(HStmt::Expr(mk(EK::Class(ClassEK::DefineField { target: Box::new(this.clone()), key, v: Box::new(v) }))));
        }
        Ok(out)
    }

    /// The constructor function of class c.
    fn class_ctor(&mut self, c: P<Node>, name: &str) -> Res<HFunc> {
        let file = self.file.file_name().to_string();
        let (id, tid) = ctor_ids(&file, c);
        self.note_src(id, c);
        let k = ctor_node(c);
        let derived = is_derived(c);
        let kind = match (derived, k) {
            (false, _) => FnKind::ClassBase,
            (true, Some(_)) => FnKind::ClassDerived,
            (true, None) => FnKind::ClassDerivedDefault,
        };
        let (params, prologue, rest) = match k {
            Some(k) => {
                for &p in k.parameters() {
                    if is_param_prop(p) && p.name().is_none_or(|n| n.kind() != Kind::Identifier) {
                        return self.err(p, "this parameter property");
                    }
                }
                let ps = self.params_full(k)?;
                self.with_arguments(k, ps)?
            }
            None => (Vec::new(), Vec::new(), false),
        };
        let was = std::mem::replace(&mut self.in_func, true);
        let mut body = Vec::new();
        if self.captured.contains(&tid) {
            body.push(HStmt::Cells(vec![tid]));
        }
        if kind == FnKind::ClassDerived {
            body.push(HStmt::Let(self.var_of(tid), Some(mk(EK::Class(ClassEK::Hole)))));
            let target = target_id(&file, k.unwrap());
            if self.captured.contains(&target) {
                body.push(HStmt::Cells(vec![target]));
                body.push(HStmt::Let(Var::Cell(target), Some(mk(EK::NewTarget))));
            }
        } else {
            if self.captured.contains(&tid) {
                body.push(HStmt::Let(Var::Cell(tid), Some(mk(EK::This))));
            }
            let inits = self.instance_init(c, mk(EK::This))?;
            body.extend(inits);
        }
        body.extend(prologue);
        if kind == FnKind::ClassBase {
            body.extend(self.param_prop_sets(c, mk(EK::This)));
        }
        if let Some(k) = k {
            self.var_cells(k.body().unwrap().statements(), &mut body);
            self.stmt_list(k.body().unwrap().statements(), &mut body)?;
        }
        if kind == FnKind::ClassDerived {
            let t = mk(EK::Read(self.var_of(tid)));
            body.push(HStmt::Return(Some(mk(EK::Class(ClassEK::CheckThis(Box::new(t)))))));
        }
        self.in_func = was;
        let mut captures = self.fn_captures.get(&id).cloned().unwrap_or_default();
        captures.sort();
        // the inline slots its instances get (tsn2_class.h tsn2_inst_cap adds the parent classes'): one per name
        let named = instance_fields(c).into_iter().chain(param_props(c)).map(|p| p.name().unwrap());
        let mut keys: std::collections::BTreeSet<String> = named.map(|n| if n.kind() == Kind::ComputedPropertyName { format!("[{}]", n.pos().source_offset().unwrap_or(0)) } else { n.text().to_string() }).collect();
        keys.extend(priv_methods(c, false).into_iter().map(|m| m.1));
        keys.extend(k.map(this_keys).unwrap_or_default());
        let inst_hint = keys.len() as u32;
        Ok(HFunc { id, kind, inst_hint, length: k.map(super::args::fn_length).unwrap_or(0), name: name.to_string(), params, rest, body, captures, gk: super::GenKind::None })
    }

    /// ClassDefinitionEvaluation. `binding`: the declaration's variable (assigned before the static elements run).
    pub(super) fn class(&mut self, c: P<Node>, binding: Option<Var>, inferred: Option<&str>) -> Res<HExpr> {
        let file = self.file.file_name().to_string();
        let name = c.name().map(|x| x.text().to_string()).or(inferred.map(|s| s.to_string())).unwrap_or_default();
        let fid = class_fid(&file, c);
        let fv = self.var_of(fid);
        let mut out = Vec::new();
        if self.captured.contains(&fid) {
            out.push(HStmt::Cells(vec![fid]));
        }
        // a named class expression's own binding
        let inner = if c.kind() == Kind::ClassExpression && c.name().is_some() {
            let d = self.decl(c);
            if self.captured.contains(&d) {
                out.push(HStmt::Cells(vec![d]));
            }
            Some(self.var_of(d))
        } else {
            None
        };
        // hidden variables captured by closures: their cells first (the constructor closure is made before they are set)
        let mut names: Vec<String> = Vec::new();
        for &m in c.members() {
            if let Some(x) = m.name()
                && x.kind() == Kind::PrivateIdentifier
                && !names.contains(&x.text().to_string())
            {
                names.push(x.text().to_string());
            }
        }
        let mut hid: Vec<DeclId> = names.iter().map(|nm| priv_id(&file, c, nm)).collect();
        for st in [false, true] {
            hid.extend(priv_methods(c, st).iter().map(|(_, nm, k)| priv_fn_id(&file, c, nm, *k)));
        }
        hid.extend(c.members().iter().copied().filter(|m| computed_field(*m)).map(|m| field_key_id(&file, m)));
        let cells: Vec<DeclId> = hid.iter().copied().filter(|d| self.captured.contains(d)).collect();
        if !cells.is_empty() {
            out.push(HStmt::Cells(cells));
        }
        // NewPrivateName for each private name the class declares
        for nm in &names {
            let v = self.var_of(priv_id(&file, c, nm));
            out.push(HStmt::Let(v, Some(mk(EK::Class(ClassEK::NewPrivateName(nm.clone()))))));
        }
        let parent = match tsrs_ast::get_class_extends_heritage_element(c) {
            Some(h) => {
                let e = h.expression().unwrap();
                if e.kind() == Kind::NullKeyword {
                    return self.err(e, "class extends null");
                }
                Some(Box::new(self.expr(e)?))
            }
            None => None,
        };
        let ctor = self.class_ctor(c, &name)?;
        out.push(HStmt::Let(fv, Some(mk(EK::Class(ClassEK::Make { ctor: Box::new(ctor), parent })))));
        let read_f = || mk(EK::Read(fv));
        let proto = || mk(EK::Get(Box::new(mk(EK::Read(fv))), Key::Name("prototype".into())));
        // methods and accessors, in source order
        for &m in c.members() {
            if computed_field(m) && !tsrs_ast::has_syntactic_modifier(m, tsrs_ast::ModifierFlags::Ambient) {
                let e = self.expr(m.name().unwrap().expression().unwrap())?;
                let v = self.var_of(field_key_id(&file, m));
                out.push(HStmt::Let(v, Some(super::pattern::prim(Prim::ToPropertyKey, vec![e]))));
                continue;
            }
            let kind = match m.kind() {
                Kind::MethodDeclaration => MethodKind::Method,
                Kind::GetAccessor => MethodKind::Getter,
                Kind::SetAccessor => MethodKind::Setter,
                _ => continue,
            };
            if m.body().is_none() {
                continue; // overload signature / abstract
            }
            let nm = m.name().unwrap();
            if nm.kind() == Kind::PrivateIdentifier {
                let mut hf = self.func(m, None)?;
                hf.name = match kind {
                    MethodKind::Method => nm.text().to_string(),
                    MethodKind::Getter => format!("get {}", nm.text()),
                    MethodKind::Setter => format!("set {}", nm.text()),
                };
                let v = self.var_of(priv_fn_id(&file, c, nm.text(), kind));
                out.push(HStmt::Let(v, Some(mk(EK::Func(Box::new(hf))))));
                continue;
            }
            let key = self.prop_key(nm)?;
            let mut hf = self.func(m, None)?;
            hf.name = match (&key, kind) {
                (Key::Name(s), MethodKind::Method) => s.clone(),
                (Key::Name(s), MethodKind::Getter) => format!("get {s}"),
                (Key::Name(s), MethodKind::Setter) => format!("set {s}"),
                _ => String::new(),
            };
            let target = if tsrs_ast::has_static_modifier(m) { read_f() } else { proto() };
            let f = mk(EK::Func(Box::new(hf)));
            out.push(HStmt::Expr(mk(EK::Class(ClassEK::DefineMethod { target: Box::new(target), key, f: Box::new(f), kind, enumerable: false }))));
        }
        let adds = self.priv_method_adds(c, true, &read_f());
        out.extend(adds);
        if let Some(v) = inner {
            out.push(HStmt::Let(v, Some(read_f())));
        }
        if let Some(v) = binding {
            out.push(HStmt::Let(v, Some(read_f())));
        }
        // static fields and blocks, in source order, with this = F
        for &m in c.members() {
            match m.kind() {
                Kind::PropertyDeclaration if tsrs_ast::has_static_modifier(m) => {
                    if tsrs_ast::has_syntactic_modifier(m, tsrs_ast::ModifierFlags::Ambient) {
                        continue;
                    }
                    let s = self.field_inits(&[m], read_f())?;
                    out.extend(s);
                }
                Kind::ClassStaticBlockDeclaration => {
                    let mut b = Vec::new();
                    self.var_cells(m.as_class_static_block_declaration().body().statements(), &mut b);
                    self.stmt_list(m.as_class_static_block_declaration().body().statements(), &mut b)?;
                    out.push(HStmt::Block(b));
                }
                Kind::PropertyDeclaration | Kind::MethodDeclaration | Kind::GetAccessor | Kind::SetAccessor | Kind::Constructor | Kind::SemicolonClassElement | Kind::IndexSignature => {}
                _ => return self.err(m, "class member"),
            }
        }
        Ok(mk(EK::Block(out, Box::new(read_f()))))
    }
}

/// The instance fields of a class (in order), `declare` fields excluded.
pub fn instance_fields(c: P<Node>) -> Vec<P<Node>> {
    c.members()
        .iter()
        .copied()
        .filter(|m| m.kind() == Kind::PropertyDeclaration && !tsrs_ast::has_static_modifier(*m) && !tsrs_ast::has_syntactic_modifier(*m, tsrs_ast::ModifierFlags::Ambient))
        .collect()
}

fn contains_fn(n: P<Node>) -> bool {
    if is_fn(n.kind()) || matches!(n.kind(), Kind::ClassExpression) {
        return true;
    }
    let mut found = false;
    n.for_each_child(&mut |c| {
        found = found || contains_fn(c);
        found
    });
    found
}

fn has_multiple_super_calls(f: P<Node>) -> bool {
    // Include parameter defaults and computed member names, excluding nested constructors.
    fn walk(n: P<Node>, f: P<Node>, k: &mut usize) {
        if n.kind() == Kind::CallExpression && n.as_call_expression().expression.kind() == Kind::SuperKeyword && this_scope(n).0 == ThisScope::Func(f) {
            *k += 1;
        }
        n.for_each_child(&mut |c| {
            walk(c, f, k);
            *k > 1
        });
    }
    let mut k = 0;
    walk(f, f, &mut k);
    k > 1
}
