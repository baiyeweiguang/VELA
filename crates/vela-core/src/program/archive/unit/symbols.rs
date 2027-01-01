//! Definition signatures and the checks possible before initialization.
use super::*;

#[derive(Serialize, Deserialize, PartialEq)]
pub(super) enum Signature {
    Value,
    NonCallable,
    Fragment,
    Element {
        names: Vec<Option<String>>,
        parameters: Vec<Parameter>,
    },
    Function {
        names: Vec<Option<String>>,
        is_macro: bool,
        parameters: Vec<Parameter>,
    },
}

#[derive(Serialize, Deserialize, PartialEq)]
pub(super) enum Parameter {
    Positional,
    Required,
    Default,
    Rest,
    Attrs,
}

fn signature(
    p: &ir::Program,
    params: &[ir::Expr],
    is_macro: bool,
    visual: bool,
) -> Result<Signature> {
    let mut parameters = Vec::with_capacity(params.len());
    for (i, e) in params.iter().enumerate() {
        parameters.push(match e.kind {
            E::Default(..) => Parameter::Default,
            E::Attrs(..) if i + 1 == params.len() => Parameter::Attrs,
            E::Rest(..)
                if i + 1 == params.len()
                    || i + 2 == params.len() && matches!(params[i + 1].kind, E::Attrs(_)) =>
            {
                Parameter::Rest
            }
            E::ArrayPattern(..) | E::ObjectPattern(..) => Parameter::Required,
            E::Id(_) if p.contracts.annotations.contains_key(&e.at) => Parameter::Required,
            E::Id(_) => Parameter::Positional,
            _ => return Err(invalid()),
        });
    }
    Ok(if !is_macro && visual {
        Signature::Element {
            names: params
                .iter()
                .map(|e| e.parameter().map(str::to_owned))
                .collect(),
            parameters,
        }
    } else {
        Signature::Function {
            names: params
                .iter()
                .map(|e| e.parameter().map(str::to_owned))
                .collect(),
            is_macro,
            parameters,
        }
    })
}

pub(super) fn interface(p: &ir::Program) -> Result<BTreeMap<String, Signature>> {
    let mut names = HashSet::new();
    for param in &p.contracts.params {
        if !frontend::is_identifier(&param.name) || !names.insert(&param.name) {
            return Err(invalid());
        }
    }
    for import in &p.imports {
        if import.names.is_empty() && !import.path.starts_with("std:") {
            return Err(invalid());
        }
        for (name, alias, _) in &import.names {
            if !(frontend::is_identifier(name) || import.namespace().is_some())
                || !frontend::is_identifier(alias)
                || !names.insert(alias)
            {
                return Err(invalid());
            }
        }
    }
    let mut exports = BTreeMap::new();
    let public: HashSet<_> = p.exports.iter().map(String::as_str).collect();
    for stmt in &p.block.code {
        for name in &stmt.names {
            if !frontend::is_identifier(name) || !names.insert(name) {
                return Err(invalid());
            }
        }
        match &stmt.kind {
            S::Function {
                name,
                params,
                is_macro,
                external,
                body,
            } if public.contains(name.as_str()) => {
                exports.insert(
                    name.clone(),
                    signature(p, params, *is_macro, *external || body.fragment_factory())?,
                );
            }
            S::Declare {
                mutable: false,
                bindings,
            } => {
                for (target, init) in bindings {
                    for name in target
                        .binding_names()
                        .into_iter()
                        .filter(|n| public.contains(n))
                    {
                        // Destructuring and computed initializers need runtime binding.
                        let value = match target.ident().and(init.as_ref()).map(|e| &e.kind) {
                            Some(
                                E::Bool(_)
                                | E::Num(_)
                                | E::Str(_)
                                | E::Units(_)
                                | E::Object(_)
                                | E::Array(_),
                            ) => Signature::NonCallable,
                            Some(E::Fragment(_)) => Signature::Fragment,
                            Some(E::Lambda(_, params, body)) => {
                                let visual = match body {
                                    Body::Block(b) => b.fragment_factory(),
                                    Body::Expr(e) => matches!(e.kind, E::Fragment(_)),
                                };
                                signature(p, params, false, visual)?
                            }
                            _ => Signature::Value,
                        };
                        exports.insert(name.to_owned(), value);
                    }
                }
            }
            _ => (),
        }
    }
    if exports.len() != p.exports.len() {
        return Err(invalid());
    }
    Ok(exports)
}

// Only a statically named member of a module namespace has an import
// signature. Ordinary objects and computed dispatch remain VM calls.
fn imported<'a>(expr: &ir::Expr, imports: &HashMap<&'a str, &Signature>) -> Option<&'a str> {
    let name;
    let key = match &expr.kind {
        E::Get(base, key, _) => {
            let E::Str(member) = &key.kind else {
                return None;
            };
            name = format!("{}.{member}", base.ident()?);
            &name
        }
        _ => expr.ident()?,
    };
    imports.get_key_value(key).map(|(&name, _)| name)
}

// Keep a shadow only until its lexical scope ends. A parameter in a sibling
// function must not disable a required-parameter check at the module root.
fn lexical<'a>(
    root: &'a Block,
    imports: &HashMap<&str, &Signature>,
    mut visit: impl FnMut(walk::Item<'a>, &HashSet<&'a str>),
) {
    use walk::Item;
    enum Task<'a> {
        Block(&'a Block),
        Visit(Item<'a>),
        Restore(&'a str),
    }
    let roots: HashSet<_> = imports
        .keys()
        .map(|name| name.split_once('.').map_or(*name, |(root, _)| root))
        .collect();
    let mut hidden = HashSet::new();
    let mut tasks = vec![Task::Block(root)];
    let mut direct = Vec::new();
    while let Some(task) = tasks.pop() {
        if let Task::Restore(name) = task {
            hidden.remove(name);
            continue;
        }
        if let Task::Visit(item) = task {
            visit(item, &hidden);
        }
        let mut hide = |key: &'a str| {
            if roots.contains(key) && hidden.insert(key) {
                tasks.push(Task::Restore(key));
            }
        };
        match task {
            Task::Block(b) => {
                for &i in &b.declarations {
                    for name in &b.code[i].names {
                        hide(name);
                    }
                }
                tasks.extend(b.code.iter().map(|s| Task::Visit(Item::S(s))));
            }
            Task::Visit(item) => {
                let params = match item {
                    Item::S(s) => match &s.kind {
                        S::Function { params, .. } => Some(params),
                        S::Loop {
                            init: Some(init), ..
                        } => {
                            for name in &init.names {
                                hide(name);
                            }
                            None
                        }
                        _ => None,
                    },
                    Item::E(e) => match &e.kind {
                        E::Lambda(name, params, _) => {
                            hide(name);
                            Some(params)
                        }
                        _ => None,
                    },
                };
                if let Some(params) = params {
                    for name in params.iter().flat_map(ir::Expr::binding_names) {
                        hide(name);
                    }
                }
                item.children(&mut direct, |_, b| tasks.push(Task::Block(b)));
                tasks.extend(direct.drain(..).map(Task::Visit));
            }
            Task::Restore(_) => unreachable!(),
        }
    }
}

// Reject definite call incompatibilities without changing JS argument
// semantics. Ordinary missing parameters bind undefined and extra arguments
// are legal. Leave spreads and dynamic dispatch with the VM.
pub(super) fn check_calls(
    p: &ir::Program,
    imports: HashMap<&str, &Signature>,
    child_call: impl Fn(usize) -> bool,
) -> Result<()> {
    if imports.is_empty() {
        return Ok(());
    }
    let mut statements = HashSet::new();
    let mut calls = Vec::new();
    let mut tags = Vec::new();
    let mut emissions = Vec::new();
    lexical(&p.block, &imports, |item, hidden| {
        let visible =
            |name: &str| !hidden.contains(name.split_once('.').map_or(name, |(root, _)| root));
        match item {
            walk::Item::S(s) => match &s.kind {
                S::Expr(e) => {
                    let e = if let E::Chain(x) = &e.kind {
                        x.as_ref()
                    } else {
                        e
                    };
                    if matches!(e.kind, E::Call(..)) {
                        statements.insert(e.at);
                    }
                }
                S::Element(name, fields, body) if visible(name) => {
                    tags.push((name.as_str(), s.at, fields, body.is_some()));
                }
                S::Setting(ir::Directive::Emit, fields, _) => {
                    if let [ir::Field::Arg(e), ..] = fields.as_slice() {
                        if let Some(name) = imported(e, &imports).filter(|n| visible(n)) {
                            emissions.push((name, e.at));
                        }
                    }
                }
                _ => {}
            },
            walk::Item::E(e) => {
                if let E::Call(f, args, _) = &e.kind {
                    if let Some(name) = imported(f, &imports).filter(|n| visible(n)) {
                        calls.push((name, e.at, args));
                    }
                }
            }
        }
    });
    for (name, at) in emissions {
        match imports.get(name) {
            None | Some(Signature::Value | Signature::Fragment) => continue,
            _ => {
                return Err(Error::new(
                    at,
                    "E_SIGNATURE",
                    format!("Imported binding '{name}' is not a fragment"),
                ))
            }
        }
    }
    for (name, at, fields, child) in tags {
        let why = match imports.get(name) {
            None | Some(Signature::Value) => continue,
            Some(Signature::Element { names, parameters }) => {
                let attrs = matches!(parameters.last(), Some(Parameter::Attrs));
                let slots = ir::element_slots_by(
                    &names[..names.len() - usize::from(attrs)],
                    Option::as_deref,
                    parameters.iter().any(|p| matches!(p, Parameter::Rest)),
                    attrs,
                    &ir::arguments_only(fields),
                    child.then_some(at),
                )?;
                let mut missing = parameters
                    .iter()
                    .map(|p| matches!(p, Parameter::Required))
                    .collect::<Vec<_>>();
                for slot in slots {
                    if let Some(required) = missing.get_mut(slot) {
                        *required = false;
                    }
                }
                if !missing.contains(&true) {
                    continue;
                }
                "requires more arguments"
            }
            Some(Signature::Function {
                is_macro: false, ..
            }) if child_call(at) || crate::svg::markup_tag(name, fields) => continue,
            _ => "is not an element",
        };
        return Err(Error::new(
            at,
            "E_SIGNATURE",
            format!("Imported binding '{name}' {why}"),
        ));
    }
    for (name, at, args) in calls.into_iter().rev() {
        if args.iter().any(|e| matches!(e.kind, E::Named(..)))
            && !args.iter().any(|e| matches!(e.kind, E::Spread(_)))
        {
            if let Some(
                Signature::Element { names, parameters }
                | Signature::Function {
                    names, parameters, ..
                },
            ) = imports.get(name)
            {
                let attrs = matches!(parameters.last(), Some(Parameter::Attrs));
                let slots = ir::element_slots_by(
                    &names[..names.len() - usize::from(attrs)],
                    Option::as_deref,
                    parameters.iter().any(|p| matches!(p, Parameter::Rest)),
                    attrs,
                    &ir::call_fields(args),
                    None,
                )?;
                if parameters
                    .iter()
                    .enumerate()
                    .any(|(i, p)| matches!(p, Parameter::Required) && !slots.contains(&i))
                {
                    return Err(Error::new(
                        at,
                        "E_SIGNATURE",
                        format!("Imported binding '{name}' requires more arguments"),
                    ));
                }
                if !matches!(
                    imports.get(name),
                    Some(Signature::Function { is_macro: true, .. })
                ) {
                    continue;
                }
            }
        }
        let why = match imports.get(name) {
            Some(Signature::NonCallable | Signature::Fragment) => "is not callable",
            Some(Signature::Function { is_macro: true, .. }) if !statements.contains(&at) => {
                "is a macro and cannot return a value"
            }
            Some(
                Signature::Function { parameters, .. } | Signature::Element { parameters, .. },
            ) if !args.iter().any(|a| matches!(a.kind, E::Spread(_)))
                && parameters
                    .iter()
                    .skip(args.len())
                    .any(|p| matches!(p, Parameter::Required)) =>
            {
                "requires more arguments"
            }
            _ => continue,
        };
        return Err(Error::new(
            at,
            "E_SIGNATURE",
            format!("Imported binding '{name}' {why}"),
        ));
    }
    Ok(())
}
