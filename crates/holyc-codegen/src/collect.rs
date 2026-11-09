//! Walks over the AST that gather functions, statics, labels and switch layout.

use super::*;

pub(crate) fn collect_fn_defs<'a>(
    function: &'a FnDecl,
    parent: Option<&str>,
    out: &mut Vec<(String, &'a FnDecl)>,
) {
    let link = match parent {
        Some(parent) => Sema::nested_link_name(parent, &function.name),
        None => function.name.clone(),
    };
    out.push((link.clone(), function));
    if let Some(body) = &function.body {
        for stmt in body {
            walk_nested_fns(stmt, &link, out);
        }
    }
}

pub(crate) fn walk_nested_fns<'a>(
    stmt: &'a Stmt,
    parent: &str,
    out: &mut Vec<(String, &'a FnDecl)>,
) {
    match stmt {
        Stmt::Fn(function) => collect_fn_defs(function, Some(parent), out),
        Stmt::Block { stmts, .. } | Stmt::Start { body: stmts, .. } => {
            for stmt in stmts {
                walk_nested_fns(stmt, parent, out);
            }
        }
        Stmt::If { then, else_, .. } => {
            walk_nested_fns(then, parent, out);
            if let Some(else_) = else_ {
                walk_nested_fns(else_, parent, out);
            }
        }
        Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::For { body, .. }
        | Stmt::Switch { body, .. } => walk_nested_fns(body, parent, out),
        Stmt::Try { body, catch, .. } => {
            walk_nested_fns(body, parent, out);
            walk_nested_fns(catch, parent, out);
        }
        _ => {}
    }
}

pub(crate) fn collect_static_decls<'a>(
    stmt: &'a Stmt,
    link: &str,
    out: &mut Vec<(String, &'a VarDecl)>,
) {
    match stmt {
        Stmt::Decl(variable) if variable.static_ => out.push((link.to_string(), variable)),
        Stmt::Block { stmts, .. } | Stmt::Start { body: stmts, .. } => {
            for stmt in stmts {
                collect_static_decls(stmt, link, out);
            }
        }
        Stmt::If { then, else_, .. } => {
            collect_static_decls(then, link, out);
            if let Some(else_) = else_ {
                collect_static_decls(else_, link, out);
            }
        }
        Stmt::While { body, .. } | Stmt::DoWhile { body, .. } | Stmt::Switch { body, .. } => {
            collect_static_decls(body, link, out);
        }
        Stmt::For { init, body, .. } => {
            if let Some(init) = init {
                collect_static_decls(init, link, out);
            }
            collect_static_decls(body, link, out);
        }
        Stmt::Try { body, catch, .. } => {
            collect_static_decls(body, link, out);
            collect_static_decls(catch, link, out);
        }
        // Nested functions are collected separately under their own link.
        _ => {}
    }
}

pub(crate) fn stmt_has_nested_fn(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Fn(_) => true,
        Stmt::Block { stmts, .. } | Stmt::Start { body: stmts, .. } => {
            stmts.iter().any(stmt_has_nested_fn)
        }
        Stmt::If { then, else_, .. } => {
            stmt_has_nested_fn(then) || else_.as_deref().is_some_and(stmt_has_nested_fn)
        }
        Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::For { body, .. }
        | Stmt::Switch { body, .. } => stmt_has_nested_fn(body),
        Stmt::Try { body, catch, .. } => stmt_has_nested_fn(body) || stmt_has_nested_fn(catch),
        _ => false,
    }
}

pub(crate) fn collect_env_decls(
    stmt: &Stmt,
    classes: &HashMap<String, ClassInfo>,
    slots: &mut HashMap<String, (i32, Ty)>,
    offset: &mut i32,
) {
    match stmt {
        Stmt::Decl(variable) => {
            if variable.static_ {
                return;
            }
            if slots.contains_key(&variable.name) {
                return;
            }
            let ty = resolve_ty(&variable.ty, classes);
            let size = ty.size().max(8);
            *offset = (*offset + 7) & !7;
            slots.insert(variable.name.clone(), (*offset, ty));
            *offset += size as i32;
        }
        Stmt::Fn(_) => {}
        Stmt::Block { stmts, .. } | Stmt::Start { body: stmts, .. } => {
            for stmt in stmts {
                collect_env_decls(stmt, classes, slots, offset);
            }
        }
        Stmt::If { then, else_, .. } => {
            collect_env_decls(then, classes, slots, offset);
            if let Some(else_) = else_ {
                collect_env_decls(else_, classes, slots, offset);
            }
        }
        Stmt::While { body, .. } | Stmt::DoWhile { body, .. } | Stmt::Switch { body, .. } => {
            collect_env_decls(body, classes, slots, offset);
        }
        Stmt::For { init, body, .. } => {
            if let Some(init) = init {
                collect_env_decls(init, classes, slots, offset);
            }
            collect_env_decls(body, classes, slots, offset);
        }
        Stmt::Try { body, catch, .. } => {
            collect_env_decls(body, classes, slots, offset);
            collect_env_decls(catch, classes, slots, offset);
        }
        _ => {}
    }
}

pub(crate) fn env_layout_for(link: &str, function: &FnDecl, sema: &Sema) -> Option<EnvLayout> {
    let body = function.body.as_ref()?;
    if !body.iter().any(stmt_has_nested_fn) {
        return None;
    }
    let mut offset = 8_i32;
    let mut slots = HashMap::new();
    if let Some(info) = sema.functions.get(link) {
        for (name, ty) in &info.params {
            let size = ty.size().max(8);
            offset = (offset + 7) & !7;
            slots.insert(name.clone(), (offset, ty.clone()));
            offset += size as i32;
        }
        if info.variadic {
            slots.insert("argc".into(), (offset, Ty::I64));
            slots.insert("argv".into(), (offset + 8, Ty::Ptr(Box::new(Ty::I64))));
            offset += 16;
        }
    }
    for stmt in body {
        collect_env_decls(stmt, &sema.classes, &mut slots, &mut offset);
    }
    offset = (offset + 7) & !7;
    Some(EnvLayout {
        slots,
        size: offset.max(8) as u32,
    })
}

#[derive(Clone, Copy)]
pub(crate) struct FlatSwitchStmt<'a> {
    pub(crate) stmt: &'a Stmt,
    pub(crate) group: Option<usize>,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct FlatSwitchGroup {
    pub(crate) start: usize,
    pub(crate) end: usize,
}

pub(crate) fn flatten_switch_body<'a>(
    stmt: &'a Stmt,
    out: &mut Vec<FlatSwitchStmt<'a>>,
    groups: &mut Vec<FlatSwitchGroup>,
    group: Option<usize>,
) {
    match stmt {
        Stmt::Block { stmts, .. } => {
            for stmt in stmts {
                flatten_switch_body(stmt, out, groups, group);
            }
        }
        Stmt::Start { body, .. } => {
            let id = groups.len();
            groups.push(FlatSwitchGroup::default());
            let start = out.len();
            for stmt in body {
                flatten_switch_body(stmt, out, groups, Some(id));
            }
            groups[id] = FlatSwitchGroup {
                start,
                end: out.len(),
            };
        }
        stmt => out.push(FlatSwitchStmt { stmt, group }),
    }
}

pub(crate) fn gather_labels(stmt: &Stmt, names: &mut Vec<String>) {
    match stmt {
        Stmt::Label { name, .. } => names.push(name.clone()),
        Stmt::Block { stmts, .. } | Stmt::Start { body: stmts, .. } => {
            for stmt in stmts {
                gather_labels(stmt, names);
            }
        }
        Stmt::If { then, else_, .. } => {
            gather_labels(then, names);
            if let Some(else_) = else_ {
                gather_labels(else_, names);
            }
        }
        Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::For { body, .. }
        | Stmt::Switch { body, .. } => gather_labels(body, names),
        Stmt::Try { body, catch, .. } => {
            gather_labels(body, names);
            gather_labels(catch, names);
        }
        Stmt::Fn(_) => {}
        _ => {}
    }
}
