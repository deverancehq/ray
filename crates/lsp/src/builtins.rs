//! Somewhere to go for what has no source: a file that describes it.
use crate::analysis::library_directory;
use lsp_types::{Location, Position, Range, Url};
use std::path::{Path, PathBuf};

const SOURCE: &str = include_str!("builtins.rose");
const NAME: &str = "builtins.rose";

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

/// Where the built-in that `detail` describes, as hover shows it, is listed.
pub fn location(detail: &str) -> Option<Location> {
    let (what, rest) = detail.split_once(' ')?;
    let found = match what {
        "type" | "permission" => find(detail),
        "function" => find(&format!("{what} {}", rest.split('(').next()?)),
        // `List<Integer>.push(..)` is listed as `List.push`.
        "method" | "property" => {
            let path = rest.split(['(', ':']).next()?;
            let base = path.split(['<', '.']).next()?;
            let member = path.rsplit('.').next()?;
            find(&format!("{base}.{member}"))
        }
        _ => None,
    };
    let (line, end) = found?;
    // The name is the last word of what was looked for.
    let written = &SOURCE.lines().nth(line as usize)?[..end];
    let start = written.rfind([' ', '.']).map_or(0, |i| i + 1);
    let range = Range { start: Position::new(line, start as u32), end: Position::new(line, end as u32) };
    Some(Location { uri: Url::from_file_path(file()?).ok()?, range })
}
