//! Global symbol tables shared by all checking passes.
use crate::Input;
use rose_hir::{Program, Type};
use rose_source::{Diagnostic, Diagnostics, Span};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug)]
pub struct Symbol<T> {
    pub item: T,
    pub public: bool,
}

#[derive(Default)]
pub struct Scope {
    pub types: HashMap<String, Symbol<usize>>,
    pub functions: HashMap<String, Symbol<usize>>,
    /// Variant name to (type, variant index).
    pub variants: HashMap<String, Symbol<(usize, usize)>>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ModuleRef {
    User(usize),
    Std(&'static str),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Perm {
    pub name: String,
    pub host: Option<String>,
}

#[derive(Clone)]
pub struct Signature {
    pub params: Vec<(String, Type)>,
    pub ret: Type,
    pub fails: Option<Type>,
    pub uses: Vec<Perm>,
    pub package: usize,
}

pub struct Env<'a> {
    pub input: &'a Input,
    /// One per input module.
    pub scopes: Vec<Scope>,
    pub prelude: Scope,
    /// Import prefix to module, per input module.
    pub imports: Vec<HashMap<String, (ModuleRef, Span)>>,
    pub used_imports: HashSet<(usize, String)>,
    /// Indexed like `program.functions`.
    pub signatures: Vec<Signature>,
    pub program: Program,
    pub diagnostics: Diagnostics,
}

impl<'a> Env<'a> {
    pub fn new(input: &'a Input) -> Self {
        Env {
            input,
            scopes: input.modules.iter().map(|_| Scope::default()).collect(),
            prelude: Scope::default(),
            imports: input.modules.iter().map(|_| HashMap::new()).collect(),
            used_imports: HashSet::new(),
            signatures: Vec::new(),
            program: Program::default(),
            diagnostics: Vec::new(),
        }
    }

    pub fn report(&mut self, diagnostic: Diagnostic) {
        self.diagnostics.push(diagnostic);
    }

    /// Looks up `name`, optionally qualified by an import prefix.
    pub fn lookup<T: Copy>(
        &mut self,
        module: usize,
        path: &[String],
        table: impl Fn(&Scope) -> &HashMap<String, Symbol<T>>,
    ) -> Option<T> {
        match path {
            [name] => table(&self.scopes[module]).get(name).or_else(|| table(&self.prelude).get(name)).map(|s| s.item),
            [prefix, name] => {
                let (target, _) = *self.imports[module].get(prefix)?;
                let ModuleRef::User(target) = target else { return None };
                let symbol = *table(&self.scopes[target]).get(name)?;
                self.used_imports.insert((module, prefix.clone()));
                symbol.public.then_some(symbol.item)
            }
            _ => None,
        }
    }

    pub fn type_name(&self, ty: &Type) -> String {
        match ty {
            Type::Unit => "Unit".into(),
            Type::Integer => "Integer".into(),
            Type::Decimal => "Decimal".into(),
            Type::Float => "Float".into(),
            Type::Boolean => "Boolean".into(),
            Type::Text => "Text".into(),
            Type::List(t) => format!("List<{}>", self.type_name(t)),
            Type::Map(k, v) => format!("Map<{}, {}>", self.type_name(k), self.type_name(v)),
            Type::Optional(t) => format!("{}?", self.type_name(t)),
            Type::Named(id) => self.program.types[*id].name.clone(),
            Type::Function(params, result) => {
                let params = params.iter().map(|p| self.type_name(p)).collect::<Vec<_>>().join(", ");
                format!("({params}) => {}", self.type_name(result))
            }
            Type::Unknown => "?".into(),
        }
    }
}
