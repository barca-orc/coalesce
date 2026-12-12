//! Shared language parser registry for doctor + failure attribution.

use coalesce_parser::ParserRegistry;
use coalesce_parser::WorkspaceRoot;
use coalesce_parser_python::PythonParser;
use coalesce_parser_rust::RustParser;
use coalesce_parser_typescript::TypeScriptParser;

pub fn default_registry() -> ParserRegistry {
    let mut registry = ParserRegistry::new();
    registry.register(Box::new(PythonParser));
    registry.register(Box::new(TypeScriptParser));
    registry.register(Box::new(RustParser));
    registry
}

/// Primary language for import blame (`blame_by_imports` supports python + typescript).
pub fn infer_blame_language(workspace: &WorkspaceRoot) -> Option<String> {
    let langs = default_registry().detect_languages(workspace);
    for pref in ["python", "typescript"] {
        if langs.iter().any(|l| *l == pref) {
            return Some(pref.to_string());
        }
    }
    None
}
