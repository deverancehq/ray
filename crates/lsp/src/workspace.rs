//! The documents the editor has open, and the last analysis of each project.
use crate::analysis::Analysis;
use lsp_types::Url;
use rose_project::Overlay;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

#[derive(Default)]
pub struct Workspace {
    pub open: Overlay,
    cache: HashMap<PathBuf, Rc<Analysis>>,
}

impl Workspace {
    pub fn set(&mut self, path: PathBuf, text: String) {
        self.open.insert(path, text);
        self.cache.clear();
    }

    pub fn close(&mut self, path: &Path) {
        self.open.remove(path);
        self.cache.clear();
    }

    pub fn invalidate(&mut self) {
        self.cache.clear();
    }

    /// The analysis that covers `uri`, its file in it, and the file's text.
    pub fn at(&mut self, uri: &Url) -> Result<(Rc<Analysis>, u32, String), String> {
        let path = uri.to_file_path().map_err(|()| "only files can be analysed".to_string())?;
        let analysis = self.analysis(&path)?;
        let file = analysis.file(&path).ok_or("this file is not part of the project")?;
        let text = analysis.source(file).to_string();
        Ok((analysis, file, text))
    }

    pub fn analysis(&mut self, path: &Path) -> Result<Rc<Analysis>, String> {
        let known = self.cache.values().find(|a| a.file(path).is_some());
        if let Some(found) = known {
            return Ok(found.clone());
        }
        let analysis = Rc::new(Analysis::new(path, &self.open)?);
        self.cache.insert(path.to_path_buf(), analysis.clone());
        Ok(analysis)
    }

    /// An analysis of the project with one file replaced, without keeping it.
    pub fn what_if(&self, changes: &[(PathBuf, String)]) -> Result<Analysis, String> {
        let mut overlay = self.open.clone();
        overlay.extend(changes.iter().cloned());
        let first = changes.first().ok_or("nothing to change")?;
        let anchor = self.open.keys().next().unwrap_or(&first.0);
        let file = if first.0.exists() { &first.0 } else { anchor };
        Analysis::new(file, &overlay)
    }
}
