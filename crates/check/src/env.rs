//! Global symbol tables shared by all checking passes.
use crate::Input;
use ray_hir::{Program, Type};
use ray_source::{Diagnostic, Diagnostics, Span};
use ray_syntax::ast;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug)]
pub struct Symbol<T> {
    pub item: T,
    pub public: bool,
}

#[derive(Clone, Default)]
pub struct Scope {
    pub types: HashMap<String, Symbol<usize>>,
    pub functions: HashMap<String, Symbol<usize>>,
    pub constants: HashMap<String, Symbol<usize>>,
    /// Variant name to (type, variant index).
    pub variants: HashMap<String, Symbol<(usize, usize)>>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ModuleRef {
    User(usize),
}

/// A name of `import a.b { name }`.
#[derive(Clone)]
pub struct Imported {
    pub target: usize,
    pub span: Span,
    /// What to delete to stop importing it.
    pub removal: Span,
    pub used: bool,
}

/// What a bounded type parameter is known to support.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Bound {
    Number,
    Ordered,
    Interface(usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Perm {
    pub name: String,
    pub host: Option<String>,
}

/// A function the runtime implements.
#[derive(Clone)]
pub struct Native {
    pub symbol: String,
    /// Which parameter names the host it reaches.
    pub host: Option<usize>,
}

/// A C symbol a `foreign function` wraps.
#[derive(Clone)]
pub struct Foreign {
    pub shim: Option<Box<str>>,
    pub variadic: Option<u32>,
    pub symbol: String,
    /// `from address`: the first parameter is what gets called.
    pub address: bool,
    pub params: Vec<ray_hir::CParam>,
    pub result: ray_hir::CType,
}

/// A permission target that is only known when the program runs.
#[derive(Clone, Debug)]
pub struct DynamicTarget {
    pub function: Option<usize>,
    pub permission: String,
    pub span: Span,
}

#[derive(Clone)]
pub struct Signature {
    pub params: Vec<(String, Type)>,
    /// Which parameters are `mutable`.
    pub mutable: Vec<bool>,
    pub ret: Type,
    pub fails: Option<Type>,
    pub uses: Vec<Perm>,
    pub native: Option<Native>,
    pub foreign: Option<Foreign>,
    /// Only callable in the header of a test.
    pub substitute: bool,
    pub param_spans: Vec<Span>,
    pub package: usize,
}

#[derive(Clone, Copy)]
pub struct Constant<'a> {
    pub module: usize,
    pub name_span: Span,
    pub ty: Option<&'a ast::TypeExpr>,
    pub value: &'a ast::Expr,
}

/// A function with type parameters, checked again for each set of types.
#[derive(Clone)]
pub struct Generic<'a> {
    pub params: Vec<usize>,
    pub module: usize,
    pub ast: &'a ast::Function,
}

/// The fields of a record or a variant as written, and the module they are in.
pub type Declared<'a> = (usize, &'a [ray_syntax::ast::Field]);

#[derive(Clone)]
pub struct Env<'a> {
    /// Set in the copy a thread checks with: what it would have allocated.
    pub log: Option<crate::body::parallel::Log>,
    pub input: &'a Input,
    /// Only diagnostics are wanted: a checked body is dropped at once.
    pub discard: bool,
    /// Modules whose bodies are trusted without checking this run.
    pub unchanged: std::collections::HashSet<usize>,
    /// Type parameter names in scope.
    pub type_params: HashMap<String, Type>,
    /// Generic type to its opaque parameters.
    pub generic_types: HashMap<usize, Vec<usize>>,
    pub instances: HashMap<(usize, Vec<Type>), usize>,
    pub instance_of: HashMap<usize, (usize, Vec<Type>)>,
    /// Instances created before their generic type was defined.
    pub pending_types: Vec<usize>,
    pub types_defined: bool,
    /// Interface templates are read: their instances can be made.
    pub interfaces_ready: bool,
    /// Fields with default values, by type and variant.
    pub field_defaults: HashMap<(usize, Option<usize>), Declared<'a>>,
    /// `where` clauses, until their functions are made.
    /// The fields of each record as written, for `reflect`.
    pub records: HashMap<usize, &'a [ray_syntax::ast::Field]>,
    /// The types declared with `foreign type`, and whether each is opaque.
    pub foreign_types: HashMap<usize, bool>,
    /// Test file to the module it is part of.
    pub parents: HashMap<usize, usize>,
    pub conditions: Vec<(usize, usize, &'a ray_syntax::ast::Expr)>,
    pub refined: HashMap<usize, crate::refine::Refinement<'a>>,
    /// Constant to the function that builds its value.
    pub constant_functions: HashMap<usize, usize>,
    /// Types whose field defaults are already made.
    pub defaulted: std::collections::HashSet<usize>,
    /// How many defaults are being read inside one another.
    pub defaulting: usize,
    /// Functions with default values, and the module that reads them.
    pub defaults: HashMap<usize, (usize, &'a ray_syntax::ast::Function)>,
    /// Every type parameter there is, standing for any type.
    pub opaques: Vec<usize>,
    pub dispatchers_ready: bool,
    /// Generic type to what it says it is, over its opaque parameters.
    pub generic_implements: HashMap<usize, Vec<Type>>,
    /// Fields, variants and implementers are all known.
    pub types_complete: bool,
    pub expanded_too_far: bool,
    /// Keys named before then.
    pub key_checks: Vec<(Type, Span)>,
    pub generics: HashMap<usize, Generic<'a>>,
    pub function_instances: HashMap<(usize, Vec<Type>), usize>,
    /// Instances still to check: (function, generic, types).
    pub queue: Vec<(usize, usize, Vec<Type>)>,
    /// A generic instance is being checked: its template already passed.
    pub in_instance: bool,
    pub index: Option<crate::index::Index>,
    /// Where each user type is declared, and each of its fields and variants.
    pub type_spans: HashMap<usize, Span>,
    pub member_spans: HashMap<(usize, String), Span>,
    /// Where each type parameter in scope is declared.
    pub type_param_spans: HashMap<String, Span>,
    pub function_symbols: HashMap<usize, usize>,
    /// What completion shows for a function whose parameters are documented.
    pub function_documentation: HashMap<usize, String>,
    pub interfaces: HashMap<usize, crate::interfaces::Interface>,
    /// Functions sharing a name, told apart by the type of their first
    /// parameter. Keyed by the one that holds the name in its scope.
    pub overloads: HashMap<usize, Vec<usize>>,
    /// The interfaces each type declares it is.
    pub implements: HashMap<usize, Vec<usize>>,
    /// Opaque type parameters with a bound.
    pub bounds: HashMap<usize, Bound>,
    pub constants: Vec<Constant<'a>>,
    /// Constants being expanded, to find the ones defined with themselves.
    pub expanding: Vec<usize>,
    /// Module that declares each user type, where its methods live.
    pub type_module: HashMap<usize, usize>,
    /// One per input module.
    pub scopes: Vec<Scope>,
    pub prelude: Scope,
    /// Import prefix to module, per input module.
    pub imports: Vec<HashMap<String, (ModuleRef, Span)>>,
    pub used_imports: HashSet<(usize, String)>,
    /// Names imported one by one, per module.
    pub imported: HashMap<(usize, String), Imported>,
    /// Indexed like `program.functions`.
    pub signatures: Vec<Signature>,
    pub program: Program,
    pub diagnostics: Diagnostics,
    /// `check --strict` reports unused parameters and `_` locals as warnings.
    pub strict: bool,
    /// Only `audit` pays for permission-use and dynamic-target tracking.
    pub collect_audit: bool,
    /// Permissions each function needs, including those only checked at run time.
    pub used_permissions: HashMap<usize, Vec<Perm>>,
    /// Permission targets that could not be known before running.
    pub dynamic_targets: Vec<DynamicTarget>,
}

impl<'a> Env<'a> {
    pub fn new(input: &'a Input) -> Self {
        Env {
            log: None,
            discard: false,
            input,
            unchanged: input.unchanged.clone(),
            type_params: HashMap::new(),
            generic_types: HashMap::new(),
            instances: HashMap::new(),
            instance_of: HashMap::new(),
            pending_types: Vec::new(),
            types_defined: false,
            interfaces_ready: false,
            field_defaults: HashMap::new(),
            records: HashMap::new(),
            foreign_types: HashMap::new(),
            parents: HashMap::new(),
            conditions: Vec::new(),
            refined: HashMap::new(),
            defaulting: 0,
            constant_functions: HashMap::new(),
            defaulted: Default::default(),
            defaults: HashMap::new(),
            opaques: Vec::new(),
            dispatchers_ready: false,
            generic_implements: HashMap::new(),
            types_complete: false,
            expanded_too_far: false,
            key_checks: Vec::new(),
            generics: HashMap::new(),
            function_instances: HashMap::new(),
            queue: Vec::new(),
            in_instance: false,
            bounds: HashMap::new(),
            index: None,
            type_spans: HashMap::new(),
            member_spans: HashMap::new(),
            type_param_spans: HashMap::new(),
            function_symbols: HashMap::new(),
            function_documentation: HashMap::new(),
            interfaces: HashMap::new(),
            overloads: HashMap::new(),
            implements: HashMap::new(),
            constants: Vec::new(),
            expanding: Vec::new(),
            type_module: HashMap::new(),
            scopes: input.modules.iter().map(|_| Scope::default()).collect(),
            prelude: Scope::default(),
            imports: input.modules.iter().map(|_| HashMap::new()).collect(),
            used_imports: HashSet::new(),
            imported: HashMap::new(),
            signatures: Vec::new(),
            program: Program::default(),
            diagnostics: Vec::new(),
            strict: false,
            collect_audit: false,
            used_permissions: HashMap::new(),
            dynamic_targets: Vec::new(),
        }
    }

    pub fn record_used(&mut self, function: Option<usize>, need: &Perm) {
        if !self.collect_audit {
            return;
        }
        let Some(id) = function else { return };
        let list = self.used_permissions.entry(id).or_default();
        if !list.iter().any(|p| p.name == need.name && p.host == need.host) {
            list.push(need.clone());
        }
    }

    pub fn record_dynamic(&mut self, function: Option<usize>, permission: &str, span: Span) {
        if !self.collect_audit {
            return;
        }
        self.dynamic_targets.push(DynamicTarget { function, permission: permission.to_string(), span });
    }

    /// Drops the body and the locals of a function nobody will compile.
    pub fn forget(&mut self, function: usize) {
        let found = &mut self.program.functions[function];
        found.body = Default::default();
        found.locals = Vec::new();
    }

    pub fn report(&mut self, diagnostic: Diagnostic) {
        self.diagnostics.push(diagnostic);
    }

    /// Every function that answers to the name `function` holds.
    pub fn overloads(&self, function: usize) -> Vec<usize> {
        self.overloads.get(&function).cloned().unwrap_or_else(|| vec![function])
    }

    /// The type a function is a method of: its first parameter, when that is a
    /// type declared by the user.
    pub fn receiver(&self, function: usize) -> Option<usize> {
        match self.signatures[function].params.first() {
            Some((_, Type::Named(id))) => Some(self.instance_of.get(id).map_or(*id, |i| i.0)),
            _ => None,
        }
    }

    /// The one of the functions under a name that takes a `ty` first.
    pub fn overload_for(&self, function: usize, ty: usize) -> Option<usize> {
        let declared = self.instance_of.get(&ty).map_or(ty, |i| i.0);
        self.overloads(function).into_iter().find(|&f| self.receiver(f) == Some(declared))
    }

    /// How to get at `name`, when another module makes it `public`.
    pub fn exporter(&self, module: usize, name: &str) -> Option<String> {
        let has = |index: usize| {
            let scope = &self.scopes[index];
            scope
                .functions
                .get(name)
                .map(|s| s.public)
                .or_else(|| scope.types.get(name).map(|s| s.public))
                .or_else(|| scope.constants.get(name).map(|s| s.public))
                .or_else(|| scope.variants.get(name).map(|s| s.public))
                == Some(true)
        };
        let package = self.input.modules[module].package;
        // What is imported already only has to name it.
        for import in &self.input.modules[module].ast.imports {
            let Some(ModuleRef::User(target)) = crate::collect::resolve_import(self.input, package, &import.path)
            else {
                continue;
            };
            // Its braces bring names alone, not the prefix.
            if !import.names.is_empty() && import.path.last().is_some_and(|last| last == name) {
                return Some(format!("add `import {}`", import.path.join(".")));
            }
            if !has(target) {
                continue;
            }
            let path = import.path.join(".");
            return Some(match import.path.last() {
                Some(prefix) if import.names.is_empty() => {
                    format!("write `{prefix}.{name}`, or `import {path} {{ {name} }}`")
                }
                _ => format!("add `{name}` to the braces of `import {path}`"),
            });
        }
        let found = (0..self.input.modules.len())
            .find(|&i| i != module && self.input.modules[i].package == package && has(i))?;
        let path = self.input.modules[found].path.join(".");
        Some(format!("write `import {}.{path} {{ {name} }}`", crate::OWN_PREFIX))
    }

    /// Looks up `name`, optionally qualified by an import prefix.
    pub fn lookup<T: Copy>(
        &mut self,
        module: usize,
        path: &[String],
        table: impl Fn(&Scope) -> &HashMap<String, Symbol<T>>,
    ) -> Option<T> {
        match path {
            [name] => {
                let found =
                    table(&self.scopes[module]).get(name).or_else(|| table(&self.prelude).get(name)).map(|s| s.item);
                if found.is_some() {
                    // In a test file the name may be one its module imports.
                    let owner = match self.parents.get(&module) {
                        Some(&parent) if !self.imported.contains_key(&(module, name.clone())) => parent,
                        _ => module,
                    };
                    if let Some(imported) = self.imported.get_mut(&(owner, name.clone())) {
                        imported.used = true;
                    }
                }
                found
            }
            [prefix, name] => {
                let (target, _) = *self.imports[module].get(prefix)?;
                let ModuleRef::User(target) = target;
                let symbol = *table(&self.scopes[target]).get(name)?;
                self.used_imports.insert((module, prefix.clone()));
                symbol.public.then_some(symbol.item)
            }
            _ => None,
        }
    }

    /// Whether values can be added and subtracted.
    pub fn is_number(&self, ty: &Type) -> bool {
        match ty {
            Type::Integer | Type::Decimal | Type::Float => true,
            Type::Named(id) => self.bounds.get(id) == Some(&Bound::Number),
            _ => false,
        }
    }

    /// Whether values can be compared with `<`.
    pub fn is_ordered(&self, ty: &Type) -> bool {
        match ty {
            Type::Text => true,
            Type::Named(id) if self.bounds.contains_key(id) => true,
            other => self.is_number(other),
        }
    }

    /// The import names of the bundled libraries, except the list methods.
    pub fn library_names(&self) -> Vec<&'a str> {
        let input = self.input;
        input
            .modules
            .iter()
            .enumerate()
            .filter(|(i, m)| Some(m.package) == input.library_package && Some(*i) != input.prelude)
            .filter_map(|(_, m)| m.path.first().map(String::as_str))
            .collect()
    }

    pub fn type_name(&self, ty: &Type) -> String {
        ray_hir::type_name(&self.program, ty)
    }
}
