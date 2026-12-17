//! uBlock Origin scriptlets, assembled without running any of uBlock
//! Origin's own build code.
//!
//! Filter rules such as `youtube.com##+js(json-prune, playerResponse.adPlacements)`
//! name a *scriptlet*: a small function injected into the page before the
//! site's own scripts, which removes the ad data from YouTube's player
//! response. Network blocking alone can't stop YouTube ads, because they
//! come from the same servers as the videos.
//!
//! uBlock Origin keeps its scriptlets in `src/js/resources/*.js` as ES
//! modules. This module reads those files as text: it collects every
//! top-level `function`/`class` definition, and every registration
//! (`registerScriptlet(fn, { name, aliases, dependencies, requiresTrust })`
//! or `builtinScriptlets.push({ name, fn, ... })`), and produces resource
//! descriptions for Brave's adblock engine. The files are only parsed here;
//! the functions run in web pages, as they do in uBlock Origin.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// One scriptlet or helper function, ready to hand to the adblock engine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Scriptlet {
    /// e.g. "json-prune.js", or "safe-self.fn" for helpers.
    pub name: String,
    pub aliases: Vec<String>,
    /// Function or class source, starting with `function name(` / `class`.
    pub source: String,
    /// Names of helper resources this one needs.
    pub dependencies: Vec<String>,
    /// Only rules from trusted lists may use it (uBlock Origin's `requiresTrust`).
    pub trusted: bool,
}

/// Relative module paths imported or re-exported by a file.
pub fn imports(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for stmt in statements_starting(text, &["import ", "import{", "export "]) {
        if let Some(path) = quoted_relative_path(stmt) {
            out.push(path);
        }
    }
    out
}

/// Resolve `rel` (like "../jsonpath.js") against the directory of `from`
/// (like "resources/shared.js"). Paths use '/'. None if it escapes the root.
pub fn join(from: &str, rel: &str) -> Option<String> {
    let mut parts: Vec<&str> = from.split('/').collect();
    parts.pop(); // the file name
    for seg in rel.split('/') {
        match seg {
            "." | "" => {}
            ".." => {
                parts.pop()?;
            }
            s => parts.push(s),
        }
    }
    Some(parts.join("/"))
}

/// Assemble scriptlets from uBlock Origin's resource files (path -> text).
pub fn assemble(files: &HashMap<String, String>) -> Vec<Scriptlet> {
    // 1. Every top-level function/class definition, by identifier.
    let mut defs: HashMap<String, String> = HashMap::new();
    // Aliases: `import { A as B }` and `export const B = A;` (B -> A).
    let mut alias: HashMap<String, String> = HashMap::new();
    for text in files.values() {
        for (name, src) in top_level_definitions(text) {
            defs.entry(name).or_insert(src);
        }
        for stmt in statements_starting(text, &["import "]) {
            if let (Some(a), Some(b)) = (stmt.find('{'), stmt.find('}')) {
                for item in stmt[a + 1..b].split(',') {
                    let w: Vec<&str> = item.split_whitespace().collect();
                    if w.len() == 3 && w[1] == "as" {
                        alias.insert(w[2].to_string(), w[0].to_string());
                    }
                }
            }
        }
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("export const ")
                && let Some((b, a)) = rest.split_once('=')
            {
                let (b, a) = (b.trim(), a.trim().trim_end_matches(';').trim());
                if is_ident(b) && is_ident(a) {
                    alias.insert(b.to_string(), a.to_string());
                }
            }
        }
    }
    let resolve = |ident: &str| -> Option<String> {
        let mut id = ident.to_string();
        for _ in 0..8 {
            if let Some(src) = defs.get(&id) {
                return Some(src.clone());
            }
            id = alias.get(&id)?.clone();
        }
        None
    };

    // 2. Registrations.
    struct Reg {
        fn_ident: String,
        name: String,
        aliases: Vec<String>,
        deps: Vec<String>, // identifiers or 'quoted names'
        trusted: bool,
    }
    let mut regs: Vec<Reg> = Vec::new();
    for text in files.values() {
        for (call, fn_arg) in [("registerScriptlet(", true), ("builtinScriptlets.push(", false)] {
            let mut from = 0;
            while let Some(i) = text[from..].find(call) {
                let start = from + i + call.len();
                from = start;
                // Only calls at the start of a line (skip comments/mentions).
                let line_start = text[..from - call.len()].rfind('\n').map(|p| p + 1).unwrap_or(0);
                if !text[line_start..from - call.len()].trim().is_empty() {
                    continue;
                }
                let Some(obj_rel) = text[start..].find('{') else { continue };
                let fn_ident = if fn_arg {
                    text[start..start + obj_rel].trim().trim_end_matches(',').trim().to_string()
                } else {
                    String::new()
                };
                let Some(obj) = balanced(&text[start + obj_rel..], '{', '}') else { continue };
                let name = string_field(obj, "name").unwrap_or_default();
                let fn_ident = if fn_arg { fn_ident } else { ident_field(obj, "fn").unwrap_or_default() };
                if name.is_empty() || fn_ident.is_empty() {
                    continue;
                }
                regs.push(Reg {
                    fn_ident,
                    name,
                    aliases: list_field(obj, "aliases"),
                    deps: list_field(obj, "dependencies"),
                    trusted: obj.contains("requiresTrust: true"),
                });
            }
        }
    }
    // Function identifier -> registered name (registerScriptlet lists
    // dependencies by function, push() by name).
    let by_ident: HashMap<String, String> =
        regs.iter().map(|r| (r.fn_ident.clone(), r.name.clone())).collect();
    let name_of = |dep: &str| -> Option<String> {
        if let Some(s) = dep.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
            return Some(s.to_string());
        }
        if let Some(n) = by_ident.get(dep) {
            return Some(n.clone());
        }
        // Aliased identifier (export const X = Y)
        let mut id = dep.to_string();
        for _ in 0..8 {
            id = alias.get(&id)?.clone();
            if let Some(n) = by_ident.get(&id) {
                return Some(n.clone());
            }
        }
        None
    };

    let mut out: Vec<Scriptlet> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for r in &regs {
        if !seen.insert(r.name.clone()) {
            continue;
        }
        let Some(source) = resolve(&r.fn_ident) else { continue };
        out.push(Scriptlet {
            name: r.name.clone(),
            aliases: r
                .aliases
                .iter()
                .map(|a| a.trim_matches('\'').to_string())
                .filter(|a| *a != r.name)
                .collect(),
            source,
            dependencies: r.deps.iter().filter_map(|d| name_of(d)).collect(),
            trusted: r.trusted,
        });
    }
    // Keep only dependencies that exist, so the engine accepts every resource.
    let names: std::collections::HashSet<String> = out.iter().map(|s| s.name.clone()).collect();
    for s in &mut out {
        s.dependencies.retain(|d| names.contains(d));
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Top-level `function name(` / `class Name` definitions (optionally
/// exported). uBlock Origin's code style closes each with `}` at column 0.
fn top_level_definitions(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let l = lines[i].strip_prefix("export ").unwrap_or(lines[i]);
        let kind = if l.starts_with("function ") {
            Some("function ")
        } else if l.starts_with("class ") {
            Some("class ")
        } else {
            None
        };
        if let Some(k) = kind {
            let name: String = l[k.len()..]
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$')
                .collect();
            if let Some(end) = (i..lines.len()).find(|&j| lines[j] == "}") {
                if !name.is_empty() {
                    let mut src = String::from(l);
                    for line in &lines[i + 1..=end] {
                        src.push('\n');
                        src.push_str(line);
                    }
                    out.push((name, src));
                }
                i = end + 1;
                continue;
            }
        }
        i += 1;
    }
    out
}

fn is_ident(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '$')
}

/// Statements beginning (at line start) with one of `prefixes`, up to `;`.
fn statements_starting<'a>(text: &'a str, prefixes: &[&str]) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut pos = 0;
    for line in text.split_inclusive('\n') {
        if prefixes.iter().any(|p| line.starts_with(p)) {
            let end = text[pos..].find(';').map(|e| pos + e).unwrap_or(text.len());
            out.push(&text[pos..end]);
        }
        pos += line.len();
    }
    out
}

fn quoted_relative_path(stmt: &str) -> Option<String> {
    for q in ['\'', '"'] {
        let mut parts = stmt.split(q);
        parts.next();
        if let Some(p) = parts.next()
            && (p.starts_with("./") || p.starts_with("../"))
            && p.ends_with(".js")
        {
            return Some(p.to_string());
        }
    }
    None
}

/// The text from an opening bracket to its matching closing bracket
/// (quotes are respected; good enough for registration objects).
fn balanced(s: &str, open: char, close: char) -> Option<&str> {
    let mut depth = 0;
    let mut quote: Option<char> = None;
    for (i, c) in s.char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '\'' || c == '"' || c == '`' => quote = Some(c),
            None if c == open => depth += 1,
            None if c == close => {
                depth -= 1;
                if depth == 0 {
                    return Some(&s[..=i]);
                }
            }
            None => {}
        }
    }
    None
}

fn field_start<'a>(obj: &'a str, key: &str) -> Option<&'a str> {
    let pat = format!("{key}:");
    let mut from = 0;
    while let Some(i) = obj[from..].find(&pat) {
        let at = from + i;
        let before = obj[..at].chars().last();
        if before.is_none_or(|c| c.is_whitespace() || c == '{' || c == ',') {
            return Some(obj[at + pat.len()..].trim_start());
        }
        from = at + pat.len();
    }
    None
}

fn string_field(obj: &str, key: &str) -> Option<String> {
    let rest = field_start(obj, key)?;
    let q = rest.chars().next().filter(|c| *c == '\'' || *c == '"')?;
    let end = rest[1..].find(q)?;
    Some(rest[1..1 + end].to_string())
}

fn ident_field(obj: &str, key: &str) -> Option<String> {
    let rest = field_start(obj, key)?;
    let id: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$').collect();
    (!id.is_empty()).then_some(id)
}

/// `[ 'a', 'b' ]` or `[ fnA, fnB ]` -> items ('quoted' kept quoted with single quotes).
fn list_field(obj: &str, key: &str) -> Vec<String> {
    let Some(rest) = field_start(obj, key) else { return Vec::new() };
    if let Some(s) = rest.strip_prefix('\'').or_else(|| rest.strip_prefix('"')) {
        // A single string instead of a list.
        return s.split(['\'', '"']).next().map(|v| vec![v.to_string()]).unwrap_or_default();
    }
    let Some(list) = balanced(rest, '[', ']') else { return Vec::new() };
    list[1..list.len() - 1]
        .split(',')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| {
            if s.starts_with('"') || s.starts_with('\'') {
                format!("'{}'", &s[1..s.len() - 1])
            } else {
                s.to_string()
            }
        })
        .collect()
}

/// Standard base64 (the adblock engine's resource format).
pub fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_standard() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn imports_and_paths() {
        let t = "import './a.js';\nimport { x } from './b.js';\nimport {\n    y as z,\n} from '../c.js';\nconst q = 'x';\n";
        assert_eq!(imports(t), ["./a.js", "./b.js", "../c.js"]);
        assert_eq!(join("resources/scriptlets.js", "./a.js").as_deref(), Some("resources/a.js"));
        assert_eq!(join("resources/shared.js", "../jsonpath.js").as_deref(), Some("jsonpath.js"));
        assert_eq!(join("a.js", "../../x.js"), None);
    }

    #[test]
    fn assembles_both_registration_styles() {
        let mut files = HashMap::new();
        files.insert(
            "resources/safe-self.js".to_string(),
            "export function safeSelf() {\n    return {};\n}\nregisterScriptlet(safeSelf, {\n    name: 'safe-self.fn',\n});\n".to_string(),
        );
        files.insert(
            "resources/json-prune.js".to_string(),
            "import { safeSelf } from './safe-self.js';\nimport { JSONPath as __JSONPath__ } from '../jsonpath.js';\nexport const JSONPath = __JSONPath__;\nregisterScriptlet(JSONPath, {\n    name: 'jsonpath.fn',\n});\nfunction jsonPrune(\n    a = '',\n) {\n    const s = safeSelf();\n    if ( a ) { return; }\n}\nregisterScriptlet(jsonPrune, {\n    name: 'json-prune.js',\n    aliases: [ 'jp.js' ],\n    dependencies: [\n        safeSelf,\n        JSONPath,\n    ],\n});\n".to_string(),
        );
        files.insert("jsonpath.js".to_string(), "export class JSONPath {\n    x() {}\n}\n".to_string());
        files.insert(
            "resources/scriptlets.js".to_string(),
            "builtinScriptlets.push({\n    name: 'trusted-thing.js',\n    requiresTrust: true,\n    fn: trustedThing,\n    dependencies: [\n        'safe-self.fn',\n    ],\n});\nfunction trustedThing() {\n}\n".to_string(),
        );
        let s = assemble(&files);
        let names: Vec<&str> = s.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["json-prune.js", "jsonpath.fn", "safe-self.fn", "trusted-thing.js"]);
        let jp = &s[0];
        assert!(jp.source.starts_with("function jsonPrune(\n"));
        assert!(jp.source.ends_with("\n}"));
        assert_eq!(jp.aliases, ["jp.js"]);
        assert_eq!(jp.dependencies, ["safe-self.fn", "jsonpath.fn"]);
        assert!(!jp.trusted);
        assert!(s[1].source.starts_with("class JSONPath {"));
        assert!(s[3].trusted && s[3].dependencies == ["safe-self.fn"]);
    }
}
