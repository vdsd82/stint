//! Putting the pieces of the IDL together, and refusing what does not fit.

use std::collections::{HashMap, HashSet};

use crate::ast::*;
use crate::{Error, error};

/// Merge what is spread over files, number the overloads, expand the
/// typedefs, and refuse what cannot stand.
pub(crate) fn check(idl: &mut Idl) -> Result<(), Error> {
    merge_partials(idl)?;
    apply_mixins(idl)?;
    merge_dictionaries(idl)?;
    number_overloads(idl)?;
    expand_typedefs(idl)?;
    Ok(())
}

/// A `partial interface` joins the interface it completes.
fn merge_partials(idl: &mut Idl) -> Result<(), Error> {
    let mut full: HashSet<String> = HashSet::new();
    for interface in &idl.interfaces {
        if interface.partial || interface.mixin {
            continue;
        }
        if !full.insert(interface.name.clone()) {
            return Err(error(format!(
                "interface `{}` is declared twice",
                interface.name
            )));
        }
    }
    let mut rest = Vec::new();
    let mut members: HashMap<String, Vec<Member>> = HashMap::new();
    let mut parents: HashMap<String, Option<String>> = HashMap::new();
    for interface in std::mem::take(&mut idl.interfaces) {
        let mut interface = interface;
        if interface.mixin {
            rest.push(interface);
            continue;
        }
        if interface.partial {
            if !full.contains(&interface.name) {
                return Err(error(format!(
                    "`partial interface {}` completes nothing: there is no `interface {}`",
                    interface.name, interface.name
                )));
            }
            members
                .entry(interface.name.clone())
                .or_default()
                .append(&mut interface.members);
            continue;
        }
        parents.insert(interface.name.clone(), interface.parent.take());
        members
            .entry(interface.name.clone())
            .or_default()
            .append(&mut interface.members);
        rest.push(interface);
    }
    idl.interfaces = rest;
    for interface in &mut idl.interfaces {
        // A mixin keeps its own members until they are applied.
        if interface.mixin {
            continue;
        }
        interface.members = members.remove(&interface.name).unwrap_or_default();
        interface.parent = parents.remove(&interface.name).flatten();
        interface.partial = false;
    }
    Ok(())
}

/// The members of a mixin go to every interface that includes it.
fn apply_mixins(idl: &mut Idl) -> Result<(), Error> {
    let mixins: Vec<Interface> = idl
        .interfaces
        .iter()
        .filter(|interface| interface.mixin)
        .cloned()
        .collect();
    let mut added: HashMap<String, Vec<Member>> = HashMap::new();
    for includes in &idl.includes {
        let Some(mixin) = mixins.iter().find(|mixin| mixin.name == includes.mixin) else {
            return Err(error(format!(
                "`{} includes {}`, but there is no `interface mixin {}`",
                includes.interface, includes.mixin, includes.mixin
            )));
        };
        if !idl
            .interfaces
            .iter()
            .any(|interface| interface.name == includes.interface && !interface.mixin)
        {
            return Err(error(format!(
                "`{} includes {}`, but there is no `interface {}`",
                includes.interface, includes.mixin, includes.interface
            )));
        }
        added
            .entry(includes.interface.clone())
            .or_default()
            .extend(mixin.members.iter().cloned());
    }
    for interface in &mut idl.interfaces {
        if interface.mixin {
            continue;
        }
        if let Some(mut members) = added.remove(&interface.name) {
            interface.members.append(&mut members);
        }
    }
    idl.interfaces.retain(|interface| !interface.mixin);
    idl.includes.clear();
    Ok(())
}

fn merge_dictionaries(idl: &mut Idl) -> Result<(), Error> {
    let mut members: HashMap<String, Vec<DictMember>> = HashMap::new();
    let mut rest = Vec::new();
    for dictionary in std::mem::take(&mut idl.dictionaries) {
        let mut dictionary = dictionary;
        members
            .entry(dictionary.name.clone())
            .or_default()
            .append(&mut dictionary.members);
        if dictionary.partial {
            continue;
        }
        dictionary.partial = false;
        rest.push(dictionary);
    }
    for dictionary in &mut rest {
        dictionary.members = members.remove(&dictionary.name).unwrap_or_default();
    }
    if !members.is_empty() {
        let name = members.keys().next().expect("not empty");
        return Err(error(format!(
            "`partial dictionary {name}` completes nothing"
        )));
    }
    idl.dictionaries = rest;
    Ok(())
}

/// Operations that share a name are overloads of one operation.
fn number_overloads(idl: &mut Idl) -> Result<(), Error> {
    for interface in &mut idl.interfaces {
        let mut seen: HashSet<String> = HashSet::new();
        let mut operations: HashMap<String, usize> = HashMap::new();
        for member in &mut interface.members {
            match member {
                Member::Operation(operation) => {
                    check_args(&operation.args).map_err(|message| {
                        error(format!(
                            "{}.{}: {message}",
                            interface.name,
                            operation.name.clone().unwrap_or_default()
                        ))
                    })?;
                    let Some(name) = &operation.name else {
                        continue;
                    };
                    operation.overload = *operations.entry(name.clone()).or_default();
                    *operations.get_mut(name).expect("just entered") += 1;
                }
                Member::Attribute(attribute) => {
                    if !seen.insert(attribute.name.clone()) {
                        return Err(error(format!(
                            "{}.{}: the attribute is declared twice",
                            interface.name, attribute.name
                        )));
                    }
                }
                Member::Constant(constant) => {
                    if !seen.insert(constant.name.clone()) {
                        return Err(error(format!(
                            "{}.{}: the constant is declared twice",
                            interface.name, constant.name
                        )));
                    }
                }
                Member::Iterable(_) => {}
            }
        }
    }
    Ok(())
}

/// Arguments have an order: the optional ones and the variadic one last.
fn check_args(args: &[Argument]) -> Result<(), String> {
    let mut optional = false;
    for (index, arg) in args.iter().enumerate() {
        if arg.optional {
            optional = true;
        } else if optional {
            return Err(format!(
                "argument `{}` is not optional, but follows one that is",
                arg.name
            ));
        }
        if arg.variadic && index + 1 != args.len() {
            return Err(format!(
                "the variadic argument `{}` must be the last",
                arg.name
            ));
        }
        if arg.default.is_some() && !arg.optional {
            return Err(format!(
                "argument `{}` has a default value but is not optional",
                arg.name
            ));
        }
    }
    Ok(())
}

/// A typedef's name stands for its type.
fn expand_typedefs(idl: &mut Idl) -> Result<(), Error> {
    let mut typedefs: HashMap<&str, &IdlType> = HashMap::new();
    for typedef in &idl.typedefs {
        if typedefs
            .insert(typedef.name.as_str(), &typedef.type_)
            .is_some()
        {
            return Err(error(format!(
                "typedef `{}` is declared twice",
                typedef.name
            )));
        }
    }
    let resolve = |type_: &IdlType| expand(type_, &typedefs, 0);
    for interface in &mut idl.interfaces {
        for member in &mut interface.members {
            match member {
                Member::Attribute(attribute) => attribute.type_ = resolve(&attribute.type_),
                Member::Operation(operation) => {
                    operation.return_type = resolve(&operation.return_type);
                    for arg in &mut operation.args {
                        arg.type_ = resolve(&arg.type_);
                    }
                }
                Member::Constant(constant) => constant.type_ = resolve(&constant.type_),
                Member::Iterable(iterable) => {
                    for arg in &mut iterable.args {
                        *arg = resolve(arg);
                    }
                }
            }
        }
    }
    Ok(())
}

fn expand(type_: &IdlType, typedefs: &HashMap<&str, &IdlType>, depth: usize) -> IdlType {
    if depth > 32 {
        return type_.clone();
    }
    match type_ {
        IdlType::Named(name) => match typedefs.get(name.as_str()) {
            Some(inner) => expand(inner, typedefs, depth + 1),
            None => type_.clone(),
        },
        IdlType::Sequence(inner) => IdlType::Sequence(Box::new(expand(inner, typedefs, depth + 1))),
        IdlType::FrozenArray(inner) => {
            IdlType::FrozenArray(Box::new(expand(inner, typedefs, depth + 1)))
        }
        IdlType::Promise(inner) => IdlType::Promise(Box::new(expand(inner, typedefs, depth + 1))),
        IdlType::Nullable(inner) => IdlType::Nullable(Box::new(expand(inner, typedefs, depth + 1))),
        IdlType::Record(key, value) => IdlType::Record(
            Box::new(expand(key, typedefs, depth)),
            Box::new(expand(value, typedefs, depth)),
        ),
        IdlType::Union(choices) => IdlType::Union(
            choices
                .iter()
                .map(|choice| expand(choice, typedefs, depth))
                .collect(),
        ),
        other => other.clone(),
    }
}
