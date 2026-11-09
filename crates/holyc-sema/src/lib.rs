//! Name resolution and light type checking.

use holyc_ast::*;
use holyc_syntax::{Span, SyntaxError};
use std::collections::HashMap;

#[derive(Clone, Debug)]
pub struct FunctionInfo {
    pub name: String,
    pub ret: Ty,
    pub params: Vec<(String, Ty)>,
    pub defaults: Vec<Option<Expr>>,
    pub variadic: bool,
    pub is_builtin: bool,
    pub link_name: String,
    pub parent_link: Option<String>,
}

#[derive(Clone, Debug)]
pub struct MemberInfo {
    pub name: String,
    pub ty: Ty,
    pub offset: i64,
    pub size: i64,
}

/// Packed class layout (TempleOS: `offset = running size; size += member_size`).
#[derive(Clone, Debug)]
pub struct ClassInfo {
    pub name: String,
    pub size: i64,
    pub union_: bool,
    pub members: Vec<MemberInfo>,
}

impl ClassInfo {
    pub fn member(&self, name: &str) -> Option<&MemberInfo> {
        self.members.iter().find(|m| m.name == name)
    }
}

pub struct Sema {
    pub functions: HashMap<String, FunctionInfo>,
    pub globals: HashMap<String, Ty>,
    pub classes: HashMap<String, ClassInfo>,
    errors: Vec<SyntaxError>,
    path: String,
    src: String,
    current_link: String,
}

impl Sema {
    /// A checker for one program. The TempleOS API (classes, globals and
    /// `_extern` builtins) is not built in: it arrives as ordinary
    /// declarations from the compatibility layer's prelude.
    pub fn new(path: &str, src: &str) -> Self {
        Self {
            functions: HashMap::new(),
            globals: HashMap::new(),
            classes: HashMap::new(),
            errors: Vec::new(),
            path: path.into(),
            src: src.into(),
            current_link: String::new(),
        }
    }

    fn register_function(&mut self, function: &FnDecl, parent_link: Option<String>) {
        // `_extern SYMBOL` without a body binds to a native implementation.
        let native = function
            .extern_name
            .clone()
            .filter(|_| function.body.is_none() && parent_link.is_none());
        let link_name = match (&native, &parent_link) {
            (Some(symbol), _) => symbol.clone(),
            (None, Some(parent)) => Self::nested_link_name(parent, &function.name),
            (None, None) => function.name.clone(),
        };
        let ret = resolve_ty(&function.ret, &self.classes);
        let params = function
            .params
            .iter()
            .map(|p| (p.name.clone(), resolve_ty(&p.ty, &self.classes)))
            .collect();
        // Builtins are looked up by their HolyC name, like top-level functions.
        let key = if native.is_some() {
            function.name.clone()
        } else {
            link_name.clone()
        };
        self.functions.insert(
            key,
            FunctionInfo {
                name: function.name.clone(),
                ret,
                params,
                defaults: function.params.iter().map(|p| p.default.clone()).collect(),
                variadic: function.variadic,
                is_builtin: native.is_some(),
                link_name: link_name.clone(),
                parent_link,
            },
        );
        if let Some(body) = &function.body {
            for stmt in body {
                self.register_nested(stmt, &link_name);
            }
        }
    }

    fn register_nested(&mut self, stmt: &Stmt, parent_link: &str) {
        match stmt {
            Stmt::Fn(function) => self.register_function(function, Some(parent_link.to_string())),
            Stmt::Block { stmts, .. } | Stmt::Start { body: stmts, .. } => {
                for stmt in stmts {
                    self.register_nested(stmt, parent_link);
                }
            }
            Stmt::If { then, else_, .. } => {
                self.register_nested(then, parent_link);
                if let Some(else_) = else_ {
                    self.register_nested(else_, parent_link);
                }
            }
            Stmt::While { body, .. }
            | Stmt::DoWhile { body, .. }
            | Stmt::For { body, .. }
            | Stmt::Switch { body, .. } => self.register_nested(body, parent_link),
            Stmt::Try { body, catch, .. } => {
                self.register_nested(body, parent_link);
                self.register_nested(catch, parent_link);
            }
            _ => {}
        }
    }

    pub fn nested_link_name(parent: &str, name: &str) -> String {
        format!("{parent}__{name}")
    }

    pub fn lookup_function(&self, name: &str) -> Option<&FunctionInfo> {
        self.lookup_function_from(name, &self.current_link)
    }

    pub fn lookup_function_from(&self, name: &str, from_link: &str) -> Option<&FunctionInfo> {
        let mut current = if from_link.is_empty() {
            None
        } else {
            Some(from_link.to_string())
        };
        while let Some(link) = current {
            let mangled = Self::nested_link_name(&link, name);
            if let Some(info) = self.functions.get(&mangled) {
                return Some(info);
            }
            current = self
                .functions
                .get(&link)
                .and_then(|info| info.parent_link.clone());
        }
        self.functions.get(name)
    }

    pub fn run(&mut self, module: &mut Module) -> Result<(), SyntaxError> {
        for item in &module.items {
            match item {
                Item::Fn(f) => self.register_function(f, None),
                Item::Class(c) => {
                    let info = layout_class(c, &self.classes);
                    self.classes.insert(c.name.clone(), info);
                }
                Item::Stmt(stmt) => collect_globals(stmt, &self.classes, &mut self.globals),
            }
        }
        for item in &module.items {
            match item {
                Item::Stmt(stmt) => collect_registry_globals(stmt, &mut self.globals),
                Item::Fn(function) => {
                    if let Some(body) = &function.body {
                        for stmt in body {
                            collect_registry_globals(stmt, &mut self.globals);
                        }
                    }
                }
                Item::Class(_) => {}
            }
        }
        for item in &mut module.items {
            if let Item::Stmt(stmt) = item {
                self.rewrite_stmt(stmt);
            }
            if let Item::Fn(f) = item {
                self.rewrite_function(f);
            }
        }
        if let Some(e) = self.errors.pop() {
            return Err(e);
        }
        Ok(())
    }

    fn rewrite_stmt(&mut self, stmt: &mut Stmt) {
        match stmt {
            Stmt::Expr { expr, span } => {
                self.rewrite_expr(expr);
                self.callify_function_ident(expr);
                let _ = span;
            }
            Stmt::Block { stmts, .. } => {
                for s in stmts {
                    self.rewrite_stmt(s);
                }
            }
            Stmt::If {
                cond, then, else_, ..
            } => {
                self.rewrite_expr(cond);
                self.rewrite_stmt(then);
                if let Some(e) = else_ {
                    self.rewrite_stmt(e);
                }
            }
            Stmt::While { cond, body, .. } | Stmt::DoWhile { cond, body, .. } => {
                self.rewrite_expr(cond);
                self.rewrite_stmt(body);
            }
            Stmt::For {
                init,
                cond,
                inc,
                body,
                ..
            } => {
                if let Some(i) = init {
                    self.rewrite_stmt(i);
                }
                if let Some(c) = cond {
                    self.rewrite_expr(c);
                }
                if let Some(i) = inc {
                    self.rewrite_expr(i);
                }
                self.rewrite_stmt(body);
            }
            Stmt::Return { expr: Some(e), .. } => self.rewrite_expr(e),
            Stmt::Switch { expr, body, .. } => {
                self.rewrite_expr(expr);
                self.rewrite_stmt(body);
            }
            Stmt::Case {
                value, range_end, ..
            } => {
                if let Some(value) = value {
                    self.rewrite_expr(value);
                }
                if let Some(range_end) = range_end {
                    self.rewrite_expr(range_end);
                }
            }
            Stmt::Start { body, .. } => {
                for s in body {
                    self.rewrite_stmt(s);
                }
            }
            Stmt::Try { body, catch, .. } => {
                self.rewrite_stmt(body);
                self.rewrite_stmt(catch);
            }
            Stmt::Throw { expr, .. } => self.rewrite_expr(expr),
            Stmt::Decl(v) => {
                if let Some(init) = &mut v.init {
                    self.rewrite_expr(init);
                    self.callify_function_ident(init);
                }
            }
            Stmt::Fn(function) => self.rewrite_function(function),
            _ => {}
        }
    }

    fn rewrite_function(&mut self, function: &mut FnDecl) {
        let link = if self.current_link.is_empty() {
            function.name.clone()
        } else {
            Self::nested_link_name(&self.current_link, &function.name)
        };
        let previous = std::mem::replace(&mut self.current_link, link);
        for param in &mut function.params {
            if let Some(default) = &mut param.default {
                self.rewrite_expr(default);
                self.callify_function_ident(default);
            }
        }
        if let Some(info) = self.functions.get_mut(&self.current_link) {
            info.defaults = function.params.iter().map(|p| p.default.clone()).collect();
        }
        if let Some(body) = &mut function.body {
            for stmt in body {
                self.rewrite_stmt(stmt);
            }
        }
        self.current_link = previous;
    }

    fn callify_function_ident(&self, expr: &mut Expr) {
        let ExprKind::Ident(name) = &expr.kind else {
            return;
        };
        if self.lookup_function(name).is_some() {
            let callee = expr.clone();
            expr.kind = ExprKind::Call {
                callee: Box::new(callee),
                args: vec![],
            };
        }
    }

    fn rewrite_expr(&mut self, expr: &mut Expr) {
        if let ExprKind::Field { base, name, .. } = &expr.kind
            && name == "jiffies"
            && matches!(&base.kind, ExprKind::Ident(base_name) if base_name == "cnts")
        {
            expr.kind = ExprKind::Call {
                callee: Box::new(Expr {
                    span: expr.span,
                    kind: ExprKind::Ident("Jiffies".into()),
                }),
                args: vec![],
            };
            return;
        }
        match &mut expr.kind {
            ExprKind::Unary { expr, .. } | ExprKind::Deref(expr) | ExprKind::Cast { expr, .. } => {
                self.rewrite_expr(expr)
            }
            ExprKind::Addr(inner) => {
                if !matches!(&inner.kind, ExprKind::Ident(n) if self.lookup_function(n).is_some()) {
                    self.rewrite_expr(inner);
                }
            }
            ExprKind::Binary { op, lhs, rhs } => {
                self.rewrite_expr(lhs);
                self.rewrite_expr(rhs);
                if op.is_assign() {
                    self.callify_function_ident(rhs);
                }
            }
            ExprKind::ChainCmp { first, rest } => {
                self.rewrite_expr(first);
                for (_, e) in rest {
                    self.rewrite_expr(e);
                }
            }
            ExprKind::Sequence(exprs) => {
                for expr in exprs {
                    self.rewrite_expr(expr);
                }
            }
            ExprKind::Call { callee, args } => {
                // A function name in callee position is already a call. Bare
                // no-argument functions elsewhere still get callified.
                if !matches!(&callee.kind, ExprKind::Ident(name) if self.lookup_function(name).is_some())
                {
                    self.rewrite_expr(callee);
                }
                for a in args.iter_mut().flatten() {
                    self.rewrite_expr(a);
                    self.callify_function_ident(a);
                }
            }
            ExprKind::Index { base, index } => {
                self.rewrite_expr(base);
                self.rewrite_expr(index);
            }
            ExprKind::InitList(values) => {
                for value in values {
                    self.rewrite_expr(value);
                }
            }
            ExprKind::Field { base, .. } => self.rewrite_expr(base),
            ExprKind::Ident(name) => {
                if name == "π" || name == "pi" {
                    expr.kind = ExprKind::Float(std::f64::consts::PI);
                } else if name == "∞" || name == "inf" {
                    expr.kind = ExprKind::Float(f64::INFINITY);
                } else if name == "TRUE" || name == "ON" || name == "true" {
                    expr.kind = ExprKind::Int(1);
                } else if name == "FALSE" || name == "OFF" || name == "false" || name == "NULL" {
                    expr.kind = ExprKind::Int(0);
                } else if name == "F64_MAX" {
                    expr.kind = ExprKind::Float(f64::MAX);
                } else if self
                    .lookup_function(name)
                    .is_some_and(|function| function.params.is_empty())
                {
                    let callee = expr.clone();
                    expr.kind = ExprKind::Call {
                        callee: Box::new(callee),
                        args: vec![],
                    };
                }
            }
            _ => {}
        }
        self.rewrite_postfix_cast(expr);
    }

    fn rewrite_postfix_cast(&mut self, expr: &mut Expr) {
        let ExprKind::Call { callee, args } = &expr.kind else {
            return;
        };
        let [Some(arg)] = args.as_slice() else {
            return;
        };
        let ExprKind::Ident(type_name) = &arg.kind else {
            return;
        };
        if self.lookup_function(type_name).is_some() {
            return;
        }
        if Ty::from_builtin(type_name).is_none() && !self.classes.contains_key(type_name) {
            return;
        }
        if let ExprKind::Ident(name) = &callee.kind
            && self.lookup_function(name).is_some()
        {
            return;
        }
        expr.kind = ExprKind::Cast {
            expr: callee.clone(),
            ty: TypeRef::Name(type_name.clone()),
        };
    }

    pub fn err(&mut self, span: Span, msg: impl Into<String>) {
        self.errors
            .push(SyntaxError::at(&self.path, &self.src, span, msg));
    }
}

fn collect_globals(
    stmt: &Stmt,
    classes: &HashMap<String, ClassInfo>,
    out: &mut HashMap<String, Ty>,
) {
    match stmt {
        Stmt::Decl(var) => {
            out.insert(var.name.clone(), resolve_ty(&var.ty, classes));
        }
        Stmt::Block { stmts, .. } => {
            for stmt in stmts {
                collect_globals(stmt, classes, out);
            }
        }
        _ => {}
    }
}

fn collect_registry_globals(stmt: &Stmt, out: &mut HashMap<String, Ty>) {
    match stmt {
        Stmt::Expr { expr, .. } => collect_registry_globals_expr(expr, out),
        Stmt::Block { stmts, .. } | Stmt::Start { body: stmts, .. } => {
            for stmt in stmts {
                collect_registry_globals(stmt, out);
            }
        }
        Stmt::If { then, else_, .. } => {
            collect_registry_globals(then, out);
            if let Some(else_) = else_ {
                collect_registry_globals(else_, out);
            }
        }
        Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::For { body, .. }
        | Stmt::Switch { body, .. } => collect_registry_globals(body, out),
        Stmt::Try { body, catch, .. } => {
            collect_registry_globals(body, out);
            collect_registry_globals(catch, out);
        }
        Stmt::Fn(function) => {
            if let Some(body) = &function.body {
                for stmt in body {
                    collect_registry_globals(stmt, out);
                }
            }
        }
        _ => {}
    }
}

fn collect_registry_globals_expr(expr: &Expr, out: &mut HashMap<String, Ty>) {
    let ExprKind::Call { callee, args } = &expr.kind else {
        return;
    };
    if matches!(&callee.kind, ExprKind::Ident(name) if name == "RegDft")
        && let Some(Some(Expr {
            kind: ExprKind::Str(defaults),
            ..
        })) = args.get(1)
    {
        for statement in defaults.split(';') {
            let declaration = statement
                .split_once('=')
                .map_or(statement, |(left, _)| left);
            let mut words = declaration.split_whitespace();
            let (Some(kind), Some(name)) = (words.next(), words.next()) else {
                continue;
            };
            if let Some(ty) = Ty::from_builtin(kind)
                && !ty.is_void()
                && !ty.is_aggregate()
            {
                out.entry(name.to_string()).or_insert(ty);
            }
        }
    }
}

pub fn resolve_ty(t: &TypeRef, classes: &HashMap<String, ClassInfo>) -> Ty {
    match t {
        TypeRef::Name(n) => {
            if let Some(b) = Ty::from_builtin(n) {
                b
            } else if let Some(c) = classes.get(n) {
                Ty::Class {
                    name: n.clone(),
                    size: c.size,
                }
            } else {
                // Unknown named type: treat as a class of size 0 so `Foo *` still works.
                Ty::Class {
                    name: n.clone(),
                    size: 0,
                }
            }
        }
        TypeRef::Ptr(inner) => Ty::Ptr(Box::new(resolve_ty(inner, classes))),
        TypeRef::Array(inner, n) => Ty::Array(Box::new(resolve_ty(inner, classes)), *n),
        TypeRef::Fun {
            ret,
            params,
            variadic,
        } => Ty::Fun {
            ret: Box::new(resolve_ty(ret, classes)),
            params: params.iter().map(|p| resolve_ty(p, classes)).collect(),
            variadic: *variadic,
        },
    }
}

fn layout_class(decl: &ClassDecl, classes: &HashMap<String, ClassInfo>) -> ClassInfo {
    let mut members = Vec::new();
    let mut size = 0i64;
    if let Some(base) = &decl.base
        && let Some(b) = classes.get(base)
    {
        members.extend(b.members.clone());
        size = b.size;
    }
    let union_base = size;
    for m in &decl.members {
        let ty = resolve_ty(&m.ty, classes);
        let sz = ty.size().max(if matches!(ty, Ty::Ptr(_) | Ty::Fun { .. }) {
            8
        } else {
            ty.size()
        });
        let offset = if decl.union_ { union_base } else { size };
        if decl.union_ {
            size = size.max(union_base + sz);
        } else {
            size = offset + sz;
        }
        members.push(MemberInfo {
            name: m.name.clone(),
            ty,
            offset,
            size: sz,
        });
    }
    ClassInfo {
        name: decl.name.clone(),
        size,
        union_: decl.union_,
        members,
    }
}
