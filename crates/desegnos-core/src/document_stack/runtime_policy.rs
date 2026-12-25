//! Positive proof for the small authored runtime subset whose layout
//! participation a declarative negative-gap rule can represent. Unknown
//! execution, writes, aliases and external code are not assumed safe.
use std::collections::BTreeSet;
use swc_common::{FileName, SourceMap};
use swc_ecma_ast::*;

#[derive(Default)]
pub(super) struct RuntimePolicy {
    pub hidden_targets: BTreeSet<String>,
}
#[derive(Clone, Default)]
struct Scope {
    values: BTreeSet<String>,
    event: Option<String>,
}
fn name(expr: &Expr) -> Option<&str> {
    expr.as_ident().map(|i| i.sym.as_ref())
}
fn text(expr: &Expr) -> Option<&str> {
    match expr {
        Expr::Lit(Lit::Str(v)) => v.value.as_str(),
        _ => None,
    }
}
fn method(member: &MemberExpr) -> Option<&str> {
    match &member.prop {
        MemberProp::Ident(v) => Some(v.sym.as_ref()),
        MemberProp::Computed(v) => text(&v.expr),
        _ => None,
    }
}
fn call_parts(call: &CallExpr) -> Option<(&Expr, &str, Vec<&Expr>)> {
    let Callee::Expr(callee) = &call.callee else {
        return None;
    };
    let Expr::Member(member) = &**callee else {
        return None;
    };
    if call.args.iter().any(|a| a.spread.is_some()) {
        return None;
    }
    Some((
        &member.obj,
        method(member)?,
        call.args.iter().map(|a| &*a.expr).collect(),
    ))
}
fn dom_lookup(expr: &Expr) -> Option<(&str, &str)> {
    let Expr::Call(call) = expr else { return None };
    let (obj, method, args) = call_parts(call)?;
    let [arg] = args.as_slice() else { return None };
    if name(obj) != Some("document") || !matches!(method, "getElementById" | "querySelector") {
        return None;
    }
    Some((method, text(arg)?))
}
fn safe_binding(name: &str) -> bool {
    !matches!(
        name,
        "window" | "document" | "console" | "undefined" | "globalThis" | "self"
    )
}
fn event_member(obj: &Expr, scope: &Scope) -> bool {
    name(obj).is_some_and(|n| scope.event.as_deref() == Some(n))
}
fn literal_options(expr: &Expr) -> bool {
    match expr {
        Expr::Lit(Lit::Bool(_)) => true,
        Expr::Object(o) => o.props.iter().all(|p| {
            let PropOrSpread::Prop(p) = p else {
                return false;
            };
            let Prop::KeyValue(p) = &**p else {
                return false;
            };
            let PropName::Ident(key) = &p.key else {
                return false;
            };
            matches!(key.sym.as_ref(), "once" | "passive" | "capture")
                && matches!(&*p.value, Expr::Lit(Lit::Bool(_)))
        }),
        _ => false,
    }
}
impl RuntimePolicy {
    fn callback(&mut self, expr: &Expr, outer: &Scope) -> bool {
        let mut scope = outer.clone();
        let mut bind = |params: &[Pat]| {
            if params.len() > 1 {
                return false;
            }
            if let Some(p) = params.first() {
                let Pat::Ident(i) = p else { return false };
                let n = i.id.sym.as_ref();
                if !safe_binding(n) || scope.values.contains(n) {
                    return false;
                }
                scope.event = Some(n.to_owned());
            }
            true
        };
        match expr {
            Expr::Arrow(a) if !a.is_async && !a.is_generator && bind(&a.params) => match &*a.body {
                ArrowFunctionBody::FunctionBody(b) => self.block(&b.stmts, &mut scope),
                ArrowFunctionBody::Expr(e) => self.expr(e, &scope),
            },
            Expr::Fn(f)
                if f.ident.is_none() && !f.function.is_async && !f.function.is_generator =>
            {
                let pats = f
                    .function
                    .params
                    .iter()
                    .map(|p| p.pat.clone())
                    .collect::<Vec<_>>();
                bind(&pats)
                    && f.function
                        .body
                        .as_ref()
                        .is_some_and(|b| self.block(&b.stmts, &mut scope))
            }
            _ => false,
        }
    }
    fn call(&mut self, call: &CallExpr, scope: &Scope) -> bool {
        let Some((obj, method, args)) = call_parts(call) else {
            return false;
        };
        let global = name(obj);
        if method == "addEventListener"
            && (matches!(global, Some("document" | "window")) || dom_lookup(obj).is_some())
        {
            return matches!(args.as_slice(),[event,_,..] if text(event).is_some())
                && (args.len() == 2 || args.len() == 3 && literal_options(args[2]))
                && self.callback(args[1], scope);
        }
        if global == Some("console")
            && matches!(method, "log" | "info" | "warn" | "error" | "debug")
        {
            return args.iter().all(|arg| self.expr(arg, scope));
        }
        if event_member(obj, scope)
            && matches!(
                method,
                "preventDefault" | "stopPropagation" | "stopImmediatePropagation"
            )
        {
            return args.is_empty();
        }
        if let Some((kind, id)) = dom_lookup(obj) {
            if kind == "getElementById"
                && matches!(
                    method,
                    "toggleAttribute" | "setAttribute" | "removeAttribute"
                )
            {
                let valid = match method {
                    "toggleAttribute" => {
                        matches!(args.as_slice(),[attribute] if text(attribute)==Some("hidden"))
                            || matches!(args.as_slice(),[attribute,force] if text(attribute)==Some("hidden")&&matches!(force,Expr::Lit(Lit::Bool(_))))
                    }
                    "removeAttribute" => {
                        matches!(args.as_slice(),[attribute] if text(attribute)==Some("hidden"))
                    }
                    "setAttribute" => {
                        matches!(args.as_slice(),[attribute,value] if text(attribute)==Some("hidden")&&text(value)==Some(""))
                    }
                    _ => false,
                };
                if valid {
                    self.hidden_targets.insert(id.to_owned());
                }
                return valid;
            }
            if matches!(method, "hasAttribute" | "getAttribute") {
                return matches!(args.as_slice(),[a] if text(a).is_some());
            }
        }
        false
    }
    fn expr(&mut self, expr: &Expr, scope: &Scope) -> bool {
        match expr {
            Expr::Lit(Lit::Null(_) | Lit::Bool(_) | Lit::Num(_) | Lit::Str(_) | Lit::BigInt(_)) => {
                true
            }
            Expr::Ident(i) => {
                scope.values.contains(i.sym.as_ref()) || i.sym.as_ref() == "undefined"
            }
            Expr::Paren(p) => self.expr(&p.expr, scope),
            Expr::Bin(b) => self.expr(&b.left, scope) && self.expr(&b.right, scope),
            Expr::Unary(u) => u.op != UnaryOp::Delete && self.expr(&u.arg, scope),
            Expr::Cond(c) => {
                self.expr(&c.test, scope) && self.expr(&c.cons, scope) && self.expr(&c.alt, scope)
            }
            Expr::Member(m) => {
                let Some(k) = method(m) else { return false };
                if event_member(&m.obj, scope) {
                    return matches!(
                        k,
                        "key"
                            | "code"
                            | "type"
                            | "button"
                            | "buttons"
                            | "ctrlKey"
                            | "shiftKey"
                            | "altKey"
                            | "metaKey"
                            | "repeat"
                            | "defaultPrevented"
                    );
                }
                dom_lookup(&m.obj).is_some()
                    && matches!(
                        k,
                        "id" | "textContent" | "value" | "tagName" | "hidden" | "checked"
                    )
            }
            Expr::Call(c) => self.call(c, scope),
            _ => false,
        }
    }
    fn stmt(&mut self, stmt: &Stmt, scope: &mut Scope) -> bool {
        match stmt {
            Stmt::Empty(_) => true,
            Stmt::Expr(e) => self.expr(&e.expr, scope),
            Stmt::Block(b) => self.block(&b.stmts, &mut scope.clone()),
            Stmt::If(i) => {
                self.expr(&i.test, scope)
                    && self.stmt(&i.cons, &mut scope.clone())
                    && i.alt
                        .as_ref()
                        .is_none_or(|s| self.stmt(s, &mut scope.clone()))
            }
            Stmt::Return(r) => r.arg.as_ref().is_none_or(|e| self.expr(e, scope)),
            Stmt::Decl(Decl::Var(v)) if v.kind != VarDeclKind::Var => v.decls.iter().all(|d| {
                let Pat::Ident(i) = &d.name else { return false };
                let n = i.id.sym.as_ref();
                if !safe_binding(n) || scope.event.as_deref() == Some(n) || scope.values.contains(n)
                {
                    return false;
                }
                if !d.init.as_ref().is_none_or(|e| self.expr(e, scope)) {
                    return false;
                }
                scope.values.insert(n.to_owned());
                true
            }),
            _ => false,
        }
    }
    fn block(&mut self, stmts: &[Stmt], scope: &mut Scope) -> bool {
        stmts.iter().all(|s| self.stmt(s, scope))
    }
    pub fn script(&mut self, source: &str, inline_handler: bool) -> bool {
        if source.trim().is_empty() {
            return true;
        }
        let source = if inline_handler {
            format!("document.addEventListener('click',function(event){{\n{source}\n}});")
        } else {
            source.to_owned()
        };
        let map = SourceMap::default();
        let file = map.new_source_file(
            FileName::Custom("negative-stack-runtime.js".into()).into(),
            source,
        );
        let mut errors = Vec::new();
        let Ok(program) = swc_ecma_parser::parse_file_as_program(
            &file,
            swc_ecma_parser::Syntax::Es(Default::default()),
            EsVersion::latest(),
            None,
            &mut errors,
        ) else {
            return false;
        };
        if !errors.is_empty() {
            return false;
        }
        let mut scope = Scope::default();
        match program {
            Program::Script(s) => self.block(&s.body, &mut scope),
            Program::Module(m) => m
                .body
                .iter()
                .all(|item| item.as_stmt().is_some_and(|s| self.stmt(s, &mut scope))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn positive_proof_accepts_literal_hidden_and_read_only_handlers_not_arbitrary_execution() {
        let mut p = RuntimePolicy::default();
        assert!(p.script("document.addEventListener('keydown', e=>{if(e.key==='x') document.getElementById('alpha').toggleAttribute('hidden');})",false));
        assert!(p.script(
            "document['getElementById']('beta')['removeAttribute']('hidden');",
            false
        ));
        assert_eq!(
            p.hidden_targets,
            BTreeSet::from(["alpha".into(), "beta".into()])
        );
        assert!(p.script("const msg='ready'; document.querySelector('#button').addEventListener('click',e=>{e.preventDefault();console.log(msg,e.type);},{once:true});",false));
        assert!(p.script("console.log(event.type);return false;", true));
        for s in [
            "document.getElementById('a').style.display='none'",
            "document.getElementById('a')['classList'].toggle('gone')",
            "const el=document.getElementById('a');el.toggleAttribute('hidden')",
            "const mutate=document.getElementById('a').toggleAttribute;mutate('hidden')",
            "document.getElementById('a').appendChild(document.createElement('div'))",
            "document.getElementById('a').remove()",
            "window['eval']('document.body.hidden=true')",
            "document.getElementById('a').toggleAttribute('style')",
            "document.getElementById('a').toggleAttribute(window.attribute)",
            "document.addEventListener('click', document.body.remove)",
            "const document={};document.addEventListener('x',()=>{})",
            "document.addEventListener('click',document=>document.addEventListener('x',()=>{}))",
            "import './runtime.js'",
        ] {
            assert!(!RuntimePolicy::default().script(s, false), "{s}");
        }
    }
}
