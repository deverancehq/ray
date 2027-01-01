//! Above each test a way to run it; above each function, how often it is used.
use crate::workspace::Workspace;
use lsp_types::*;
use ray_check::index::SymbolKind;
use ray_syntax::ast::ItemKind;

pub fn lenses(workspace: &mut Workspace, params: CodeLensParams) -> Result<Vec<CodeLens>, String> {
    let uri = params.text_document.uri;
    let (analysis, file, _) = workspace.at(&uri)?;
    let items = analysis.module_of(file).map(|m| m.ast.items.as_slice()).unwrap_or_default();
    let lens = |range, title: String, command: &str, arguments| CodeLens {
        range,
        command: Some(Command { title, command: command.into(), arguments: Some(arguments) }),
        data: None,
    };
    let argument = serde_json::Value::String(uri.to_string());
    let mut out = Vec::new();
    for item in items {
        match &item.kind {
            ItemKind::Test(f) if !f.name.starts_with([ray_check::EXAMPLE, ray_check::BENCHMARK]) => {
                let range = analysis.range(f.name_span);
                let name = serde_json::Value::String(f.name.clone());
                out.push(lens(range, "$(beaker) Run test".into(), "rayline.test", vec![argument.clone(), name]));
            }
            ItemKind::Function(f) if f.name == "main" => {
                out.push(lens(
                    analysis.range(f.name_span),
                    "$(play) Run".into(),
                    "rayline.run",
                    vec![argument.clone()],
                ));
            }
            ItemKind::Function(f) => {
                let Some(symbol) = analysis.index.find(f.name_span, SymbolKind::Function) else { continue };
                let places: Vec<Location> = analysis
                    .index
                    .uses(symbol)
                    .iter()
                    .filter(|o| !o.is_definition)
                    .filter_map(|o| analysis.location(o.span))
                    .collect();
                let range = analysis.range(f.name_span);
                let title = format!("{} reference{}", places.len(), if places.len() == 1 { "" } else { "s" });
                let arguments = vec![
                    argument.clone(),
                    serde_json::to_value(range.start).unwrap_or_default(),
                    serde_json::to_value(places).unwrap_or_default(),
                ];
                out.push(lens(range, title, "rayline.references", arguments));
            }
            _ => {}
        }
    }
    Ok(out)
}
