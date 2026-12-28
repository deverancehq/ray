use crate::text;
use crate::workspace::Workspace;
use lsp_types::*;

/// The smallest run of whole lines that turns `old` into `new`.
fn edit(old: &str, new: &str) -> Option<TextEdit> {
    if old == new {
        return None;
    }
    let before: Vec<&str> = old.split_inclusive('\n').collect();
    let after: Vec<&str> = new.split_inclusive('\n').collect();
    let head = before.iter().zip(&after).take_while(|(a, b)| a == b).count();
    let room = before.len().min(after.len()) - head;
    let tail = before.iter().rev().zip(after.iter().rev()).take(room).take_while(|(a, b)| a == b).count();
    let start: usize = before[..head].iter().map(|l| l.len()).sum();
    let end = old.len() - before[before.len() - tail..].iter().map(|l| l.len()).sum::<usize>();
    let replacement = after[head..after.len() - tail].concat();
    Some(TextEdit { range: text::range(old, start, end), new_text: replacement })
}

fn formatted(workspace: &mut Workspace, uri: &Url) -> Result<Option<TextEdit>, String> {
    let path = uri.to_file_path().map_err(|()| "not a file")?;
    let source = match workspace.open.get(&path) {
        Some(text) => text.clone(),
        None => std::fs::read_to_string(&path).map_err(|e| e.to_string())?,
    };
    // Code that does not parse is left as it is.
    Ok(rose_format::format(&source).ok().and_then(|new| edit(&source, &new)))
}

pub fn document(workspace: &mut Workspace, params: DocumentFormattingParams) -> Result<Vec<TextEdit>, String> {
    Ok(formatted(workspace, &params.text_document.uri)?.into_iter().collect())
}

/// The formatter works on whole files; its change applies when it touches the
/// selection.
pub fn range(workspace: &mut Workspace, params: DocumentRangeFormattingParams) -> Result<Vec<TextEdit>, String> {
    let wanted = params.range;
    let touches = |e: &TextEdit| e.range.start.line <= wanted.end.line && wanted.start.line <= e.range.end.line;
    Ok(formatted(workspace, &params.text_document.uri)?.into_iter().filter(touches).collect())
}

pub fn on_type(workspace: &mut Workspace, params: DocumentOnTypeFormattingParams) -> Result<Vec<TextEdit>, String> {
    Ok(formatted(workspace, &params.text_document_position.text_document.uri)?.into_iter().collect())
}
