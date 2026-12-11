// Engineered by uncoalesced

use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq)]
pub struct Symbol {
    pub name: String,
    pub kind: String,
    pub sig: String,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedFile {
    pub lang: String,
    pub lines: usize,
    pub symbols: Vec<Symbol>,
    pub imports: Vec<String>,
    pub call_refs: Vec<String>,
}

pub fn detect_lang(path: &str) -> &'static str {
    let lower = path.to_lowercase();
    if lower.ends_with(".rs") {
        "rust"
    } else if lower.ends_with(".py") {
        "python"
    } else if lower.ends_with(".js") || lower.ends_with(".jsx") || lower.ends_with(".mjs") {
        "js"
    } else if lower.ends_with(".ts") || lower.ends_with(".tsx") {
        "ts"
    } else if lower.ends_with(".go") {
        "go"
    } else if lower.ends_with(".c") || lower.ends_with(".h") {
        "c"
    } else if lower.ends_with(".cpp") || lower.ends_with(".hpp") || lower.ends_with(".cc") {
        "cpp"
    } else if lower.ends_with(".md") || lower.ends_with(".markdown") {
        "markdown"
    } else {
        "text"
    }
}

pub fn parse_bytes(rel_path: &str, bytes: &[u8]) -> Option<ParsedFile> {
    let check_len = bytes.len().min(8192);
    if bytes[..check_len].contains(&0) {
        return None;
    }

    let content = match std::str::from_utf8(bytes) {
        Ok(s) => s,
        Err(_) => return None,
    };

    let lang = detect_lang(rel_path);
    let lines_vec: Vec<&str> = content.lines().collect();
    let total_lines = lines_vec.len();

    let mut symbols = Vec::new();
    let mut imports_set = HashSet::new();
    let mut call_refs_set = HashSet::new();

    let keywords_excl: HashSet<&str> = [
        "if", "for", "while", "match", "return", "fn", "def", "class", "switch", "catch", "else",
        "let", "var", "const", "pub", "use", "import", "from", "func", "struct", "enum", "trait",
        "impl", "mod", "type", "interface", "async", "await", "print", "println", "panic",
    ]
    .iter()
    .cloned()
    .collect();

    for (idx, line_str) in lines_vec.iter().enumerate() {
        let line_num = idx + 1;
        let trimmed = line_str.trim();

        if lang == "markdown" {
            if trimmed.starts_with('#') {
                let sig = truncate_chars(trimmed, 120);
                let name = trimmed.trim_start_matches('#').trim().to_string();
                if !name.is_empty() {
                    symbols.push(Symbol {
                        name,
                        kind: "heading".to_string(),
                        sig,
                        line: line_num,
                    });
                }
            }
        } else {
            let patterns = [
                ("fn ", "function"),
                ("pub fn ", "function"),
                ("async fn ", "function"),
                ("struct ", "struct"),
                ("pub struct ", "struct"),
                ("enum ", "enum"),
                ("pub enum ", "enum"),
                ("trait ", "trait"),
                ("pub trait ", "trait"),
                ("impl ", "impl"),
                ("mod ", "mod"),
                ("pub mod ", "mod"),
                ("def ", "function"),
                ("async def ", "function"),
                ("class ", "class"),
                ("function ", "function"),
                ("interface ", "interface"),
                ("type ", "type"),
                ("func ", "function"),
            ];

            for (pat, kind) in &patterns {
                if trimmed.starts_with(pat) || trimmed.contains(&format!(" {}", pat)) {
                    let rest = trimmed.strip_prefix(pat).unwrap_or_else(|| {
                        let pos = trimmed.find(pat).unwrap();
                        &trimmed[pos + pat.len()..]
                    });
                    let name_token = rest
                        .split(|c: char| !c.is_alphanumeric() && c != '_')
                        .next()
                        .unwrap_or("");
                    if !name_token.is_empty() && !keywords_excl.contains(name_token) {
                        let sig = truncate_chars(trimmed, 120);
                        symbols.push(Symbol {
                            name: name_token.to_string(),
                            kind: kind.to_string(),
                            sig,
                            line: line_num,
                        });
                        break;
                    }
                }
            }
        }

        if trimmed.starts_with("use ")
            || trimmed.starts_with("import ")
            || trimmed.starts_with("from ")
            || trimmed.starts_with("#include")
        {
            imports_set.insert(trimmed.to_string());
        }

        let bytes_line = line_str.as_bytes();
        let mut i = 0;
        while i < bytes_line.len() {
            let start = i;
            while i < bytes_line.len()
                && (bytes_line[i].is_ascii_alphanumeric() || bytes_line[i] == b'_')
            {
                i += 1;
            }
            if i > start {
                let ident = &line_str[start..i];
                let mut peek = i;
                while peek < bytes_line.len() && bytes_line[peek].is_ascii_whitespace() {
                    peek += 1;
                }
                if peek < bytes_line.len() && bytes_line[peek] == b'(' {
                    if !keywords_excl.contains(ident) && ident.len() > 1 {
                        call_refs_set.insert(ident.to_string());
                    }
                }
            }
            i += 1;
        }
    }

    let mut imports: Vec<String> = imports_set.into_iter().collect();
    imports.sort();

    let mut call_refs: Vec<String> = call_refs_set.into_iter().collect();
    call_refs.sort();

    Some(ParsedFile {
        lang: lang.to_string(),
        lines: total_lines,
        symbols,
        imports,
        call_refs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_detect_lang() {
        assert_eq!(detect_lang("main.rs"), "rust");
        assert_eq!(detect_lang("script.py"), "python");
        assert_eq!(detect_lang("app.jsx"), "js");
        assert_eq!(detect_lang("component.tsx"), "ts");
        assert_eq!(detect_lang("main.go"), "go");
        assert_eq!(detect_lang("test.c"), "c");
        assert_eq!(detect_lang("test.cpp"), "cpp");
        assert_eq!(detect_lang("README.md"), "markdown");
        assert_eq!(detect_lang("unknown.xyz"), "text");
    }

    #[test]
    fn test_parse_binary() {
        let bytes = vec![0x48, 0x65, 0x6c, 0x6c, 0x6f, 0x00, 0x57, 0x6f, 0x72, 0x6c, 0x64];
        assert_eq!(parse_bytes("test.rs", &bytes), None);
    }

    #[test]
    fn test_parse_rust() {
        let code = b"use std::collections::HashMap;\n\npub fn hello_world(x: i32) -> i32 {\n    println!(\"hello\");\n    compute_sum(x, 5)\n}\n";
        let parsed = parse_bytes("main.rs", code).unwrap();
        assert_eq!(parsed.lang, "rust");
        assert!(parsed.symbols.iter().any(|s| s.name == "hello_world"));
        assert!(parsed.imports.contains(&"use std::collections::HashMap;".to_string()));
        assert!(parsed.call_refs.contains(&"compute_sum".to_string()));
    }

    #[test]
    fn test_parse_python() {
        let code = b"import os\n\ndef my_func(a, b):\n    return compute_sum(a, b)\n";
        let parsed = parse_bytes("script.py", code).unwrap();
        assert_eq!(parsed.lang, "python");
        assert!(parsed.symbols.iter().any(|s| s.name == "my_func"));
        assert!(parsed.imports.contains(&"import os".to_string()));
        assert!(parsed.call_refs.contains(&"compute_sum".to_string()));
    }

    #[test]
    fn test_parse_markdown() {
        let code = b"# Heading 1\nSome text\n## Heading 2\n";
        let parsed = parse_bytes("doc.md", code).unwrap();
        assert_eq!(parsed.lang, "markdown");
        assert_eq!(parsed.symbols.len(), 2);
        assert_eq!(parsed.symbols[0].name, "Heading 1");
    }

    #[test]
    fn test_long_utf8_signature_does_not_panic() {
        let pad = "a".repeat(118);
        let md = format!("# {pad}\u{2014}tail\n");
        let parsed_md = parse_bytes("doc.md", md.as_bytes()).unwrap();
        assert_eq!(parsed_md.symbols.len(), 1);
        assert!(parsed_md.symbols[0].sig.chars().count() <= 120);

        let rs = format!("pub fn long_name() {{ /* {pad}\u{00e9}\u{1f680} */ }}\n");
        let parsed_rs = parse_bytes("lib.rs", rs.as_bytes()).unwrap();
        assert_eq!(parsed_rs.symbols[0].name, "long_name");
        assert!(parsed_rs.symbols[0].sig.chars().count() <= 120);
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}
