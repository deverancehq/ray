use ray_syntax::ast::Module;

/// What `import` starts with for a file of the same package: the directory its
/// code is in.
pub const OWN_PREFIX: &str = "source";

pub struct PackageInput {
    pub name: String,
    /// Name used in `import` mapped to the index of the package.
    pub dependencies: Vec<(String, usize)>,
    /// Upper bound of permissions granted by whoever depends on it, as
    /// `name` or `name:host`. `None` for the packages being developed.
    pub allow: Option<Vec<String>>,
    /// Whether its tests are part of this build.
    pub tests: bool,
}

pub struct ModuleInput {
    pub package: usize,
    /// Path below `source/`, without extension.
    pub path: Vec<String>,
    pub file: u32,
    pub ast: Module,
}

pub struct Input {
    pub packages: Vec<PackageInput>,
    pub modules: Vec<ModuleInput>,
    /// Modules whose bodies are known to be correct. Only for checking: the
    /// program built with them is incomplete.
    pub unchanged: std::collections::HashSet<usize>,
    /// Module with the list functions written in Ray.
    pub prelude: Option<usize>,
    /// The package of the bundled libraries, the only one allowed `native`.
    pub library_package: Option<usize>,
    /// Files and tests out of their place, found while loading.
    pub layout: Vec<ray_source::Diagnostic>,
}
