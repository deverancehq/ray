//! What every name means and where it is declared, for editors. Filled only
//! when asked for; the compiler does not pay for it.
use ray_source::Span;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SymbolKind {
    Function,
    Method,
    Type,
    Variant,
    Field,
    Constant,
    Local,
    Parameter,
    Module,
    TypeParameter,
}

#[derive(Clone, Debug)]
pub struct Symbol {
    pub name: String,
    pub kind: SymbolKind,
    /// The name where it is declared; none for built-ins.
    pub definition: Option<Span>,
    /// The signature or type, as Ray would write it.
    pub detail: String,
    pub documentation: Option<String>,
    /// Where the type of a value is declared.
    pub type_definition: Option<Span>,
}

#[derive(Clone, Copy, Debug)]
pub struct Occurrence {
    pub span: Span,
    pub symbol: usize,
    pub is_definition: bool,
}

/// A call, for signature help and parameter hints.
#[derive(Clone, Debug)]
pub struct Call {
    pub span: Span,
    pub label: String,
    pub parameters: Vec<String>,
    /// Each written argument and the parameter it fills.
    pub arguments: Vec<(Span, usize, bool)>,
    pub documentation: Option<String>,
}

/// Something that can be written at the cursor.
#[derive(Clone, Debug)]
pub struct Item {
    pub label: String,
    pub kind: SymbolKind,
    pub detail: String,
    pub documentation: Option<String>,
    /// A snippet to insert instead of the label.
    pub insert: Option<String>,
    /// A library that must be imported for it to work.
    pub import: Option<String>,
}

/// The name the editor writes at the cursor to ask what fits there.
pub const CURSOR: &str = "ray__cursor";

#[derive(Clone, Default)]
pub struct Index {
    pub symbols: Vec<Symbol>,
    pub occurrences: Vec<Occurrence>,
    pub calls: Vec<Call>,
    /// Where the type of an unannotated name can be shown.
    pub type_hints: Vec<(Span, String)>,
    /// What fits at `CURSOR`, when the source has one.
    pub completions: Vec<Item>,
    /// Symbols that are one thing to rename: a method of an interface and the
    /// functions that answer to it.
    pub related: Vec<(usize, usize)>,
    /// A type and an interface it says it is.
    pub implements: Vec<(usize, usize)>,
    by_definition: HashMap<(Span, SymbolKind), usize>,
    builtins: HashMap<String, usize>,
}

impl Index {
    /// The symbol declared at `definition`, created once.
    pub fn declare(&mut self, symbol: Symbol) -> usize {
        let Some(definition) = symbol.definition else { return self.builtin(symbol) };
        let key = (definition, symbol.kind);
        if let Some(&id) = self.by_definition.get(&key) {
            return id;
        }
        let id = self.symbols.len();
        self.by_definition.insert(key, id);
        self.symbols.push(symbol);
        self.occurrences.push(Occurrence { span: definition, symbol: id, is_definition: true });
        id
    }

    pub fn builtin(&mut self, symbol: Symbol) -> usize {
        if let Some(&id) = self.builtins.get(&symbol.detail) {
            return id;
        }
        let id = self.symbols.len();
        self.builtins.insert(symbol.detail.clone(), id);
        self.symbols.push(symbol);
        id
    }

    pub fn find(&self, definition: Span, kind: SymbolKind) -> Option<usize> {
        self.by_definition.get(&(definition, kind)).copied()
    }

    pub fn record(&mut self, span: Span, symbol: usize) {
        self.occurrences.push(Occurrence { span, symbol, is_definition: false });
    }

    /// The occurrence covering an offset; its end counts too.
    pub fn at(&self, file: u32, offset: u32) -> Option<Occurrence> {
        self.occurrences
            .iter()
            .filter(|o| o.span.file == file && o.span.start <= offset && offset <= o.span.end)
            .min_by_key(|o| o.span.end - o.span.start)
            .copied()
    }

    /// The symbol and everything that has to be renamed with it.
    pub fn group(&self, symbol: usize) -> Vec<usize> {
        let mut found = vec![symbol];
        let mut next = 0;
        while next < found.len() {
            let one = found[next];
            for &(a, b) in &self.related {
                for (this, other) in [(a, b), (b, a)] {
                    if this == one && !found.contains(&other) {
                        found.push(other);
                    }
                }
            }
            next += 1;
        }
        found
    }

    /// Every place a symbol is written, without repeats.
    pub fn uses(&self, symbol: usize) -> Vec<Occurrence> {
        let mut found: Vec<Occurrence> = self.occurrences.iter().filter(|o| o.symbol == symbol).copied().collect();
        found.sort_by_key(|o| (o.span.file, o.span.start, !o.is_definition));
        found.dedup_by_key(|o| o.span);
        found
    }
}
