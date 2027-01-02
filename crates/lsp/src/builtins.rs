//! Somewhere to go for what has no source: a file that describes it.
use crate::analysis::library_directory;
use lsp_types::{Location, Position, Range, Url};
use std::path::{Path, PathBuf};

const SOURCE: &str = include_str!("builtins.ray");
const NAME: &str = "builtins.ray";

fn file() -> Option<PathBuf> {
    let file = library_directory()?.join(NAME);
    if std::fs::read_to_string(&file).ok().as_deref() != Some(SOURCE) {
        std::fs::write(&file, SOURCE).ok()?;
    }
    Some(file)
}

/// It is a description, not a program: nothing is checked in it.
pub fn is(path: &Path) -> bool {
    library_directory().is_some_and(|d| path == d.join(NAME))
}

/// The line that starts with `key`, whole words only.
fn find(key: &str) -> Option<(u32, usize)> {
    SOURCE.lines().enumerate().find_map(|(line, text)| {
        let rest = text.strip_prefix(key)?;
        let whole = !rest.starts_with(|c: char| c.is_alphanumeric() || c == '_');
        whole.then_some((line as u32, key.len()))
    })
}

/// The first type listed with `member`.
fn any(member: &str) -> Option<(u32, usize)> {
    SOURCE.lines().find_map(|text| {
        let (base, rest) = text.split_once('.')?;
        let named = rest.strip_prefix(member)?.starts_with(['(', ':', '<']);
        named.then(|| find(&format!("{base}.{member}")))?
    })
}

/// The line that lists the built-in `detail` describes, as hover shows it,
/// and where its name ends.
fn listed(detail: &str) -> Option<(u32, usize)> {
    let (what, rest) = detail.split_once(' ')?;
    let found = match what {
        "type" | "permission" => find(detail),
        "function" => find(&format!("{what} {}", rest.split('(').next()?)),
        // `List<Integer>.push(..)` is listed as `List.push`.
        "method" | "property" => {
            let path = rest.split(['(', ':']).next()?;
            let base = path.split(['<', '.']).next()?;
            let member = path.rsplit('.').next()?;
            // A type of yours over a built-in one, such as `type Id = Text`.
            find(&format!("{base}.{member}")).or_else(|| any(member))
        }
        _ => None,
    };
    found
}

/// What is written above the line of a built-in.
pub fn documentation(detail: &str) -> Option<String> {
    let (line, _) = listed(detail)?;
    let above: Vec<&str> = SOURCE.lines().take(line as usize).collect();
    let lines = above.iter().rev().map_while(|l| l.strip_prefix("///"));
    let mut lines: Vec<&str> = lines.map(str::trim_start).collect();
    lines.reverse();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

pub fn location(detail: &str) -> Option<Location> {
    let (line, end) = listed(detail)?;
    // The name is the last word of what was looked for.
    let written = &SOURCE.lines().nth(line as usize)?[..end];
    let start = written.rfind([' ', '.']).map_or(0, |i| i + 1);
    let range = Range { start: Position::new(line, start as u32), end: Position::new(line, end as u32) };
    Some(Location { uri: Url::from_file_path(file()?).ok()?, range })
}

#[cfg(test)]
mod tests {
    use ray_check::builtins::{C_TYPES, FUNCTIONS, METHODS, SCALARS, TYPES};

    #[test]
    fn everything_built_in_is_described() {
        let types = TYPES.iter().map(|(name, _)| *name);
        let types = types.chain(C_TYPES.iter().copied()).chain(SCALARS.iter().map(|(name, _)| *name));
        let mut wanted: Vec<String> = types.map(|name| format!("type {name}")).collect();
        wanted.extend(METHODS.iter().flat_map(|(of, names)| names.iter().map(move |n| format!("{of}.{n}"))));
        wanted.extend(FUNCTIONS.iter().map(|name| format!("function {name}")));
        wanted.extend(ray_check::PERMISSIONS.iter().map(|name| format!("permission {name}")));
        let missing: Vec<&String> = wanted.iter().filter(|key| super::find(key).is_none()).collect();
        assert!(missing.is_empty(), "not in builtins.ray: {missing:?}");
    }
}
