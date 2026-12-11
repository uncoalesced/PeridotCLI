// Engineered by uncoalesced
//! Repository indexing, graph analysis, caching, and serialization engine.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

pub use crate::parse::{parse_bytes, Symbol};
pub use crate::git::collect_git_info;
pub use crate::hash::sha256_hex;
pub use crate::store::write_atomic;

#[derive(Debug, Clone, PartialEq)]
pub struct IndexedFile {
    pub path: String,
    pub lang: String,
    pub sha256: String,
    pub lines: usize,
    pub symbols: Vec<Symbol>,
    pub imports: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GraphEdge {
    pub from: String,
    pub to: String,
    pub kind: String,
    pub confidence: String,
    pub weight: f64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct GraphData {
    pub head: Option<String>,
    pub files: Vec<IndexedFile>,
    pub edges: Vec<GraphEdge>,
    pub god_nodes: Vec<String>,
    pub communities: BTreeMap<String, Vec<String>>,
    pub rehashed: usize,
}

const IGNORE_DIRS: &[&str] = &[
    ".git",
    ".peridot",
    "target",
    "node_modules",
    "venv",
    ".venv",
    "__pycache__",
    "dist",
    "build",
    ".pytest_cache",
    ".ruff_cache",
    "models",
];

pub fn index_repo(root: &Path, mem_dir: &Path, max_commits: usize) -> Result<GraphData, String> {
    let mut files_cache_path = mem_dir.to_path_buf();
    files_cache_path.push("index");
    files_cache_path.push("files.cache");

    let mut old_cache: HashMap<String, (u64, u64, String)> = HashMap::new();
    if let Ok(content) = fs::read_to_string(&files_cache_path) {
        for line in content.lines() {
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() == 4 {
                if let (Ok(mtime), Ok(size)) = (parts[1].parse::<u64>(), parts[2].parse::<u64>()) {
                    old_cache.insert(parts[0].to_string(), (mtime, size, parts[3].to_string()));
                }
            }
        }
    }

    let graph_json_path = mem_dir.join("index").join("graph.json");
    let mut existing_file_count = 0;
    if graph_json_path.exists() {
        if let Ok(g_old) = load_graph(mem_dir) {
            existing_file_count = g_old.files.len();
        }
    }

    let mut discovered_files = Vec::new();
    walk_dir_recursive(root, root, &mut discovered_files)?;

    let mut indexed_files = Vec::new();
    let mut new_cache_lines = Vec::new();
    let mut rehashed_count = 0;

    let mut symbol_to_files: HashMap<String, Vec<String>> = HashMap::new();
    let mut file_calls: HashMap<String, HashSet<String>> = HashMap::new();

    const MAX_PARSE_BYTES: u64 = 2 * 1024 * 1024;

    for (rel_path, abs_path) in discovered_files {
        if tools::is_secret_file(&abs_path) {
            continue;
        }

        let meta = match fs::metadata(&abs_path) {
            Ok(m) => m,
            Err(_) => continue,
        };

        let mtime_secs = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let size = meta.len();
        if size > MAX_PARSE_BYTES {
            continue;
        }

        let bytes = match fs::read(&abs_path) {
            Ok(b) => b,
            Err(_) => continue,
        };

        let sha256_val = if let Some((cached_mtime, cached_size, cached_sha)) = old_cache.get(&rel_path) {
            if *cached_mtime == mtime_secs && *cached_size == size {
                cached_sha.clone()
            } else {
                rehashed_count += 1;
                sha256_hex(&bytes)
            }
        } else {
            rehashed_count += 1;
            sha256_hex(&bytes)
        };

        new_cache_lines.push(format!("{}\t{}\t{}\t{}", rel_path, mtime_secs, size, sha256_val));

        let parsed = parse_bytes(&rel_path, &bytes).unwrap_or_else(|| crate::parse::ParsedFile {
            lang: crate::parse::detect_lang(&rel_path).to_string(),
            lines: 0,
            symbols: Vec::new(),
            imports: Vec::new(),
            call_refs: Vec::new(),
        });

        let mut seen_syms = HashSet::new();
        for s in &parsed.symbols {
            if seen_syms.insert(s.name.clone()) {
                symbol_to_files.entry(s.name.clone()).or_default().push(rel_path.clone());
            }
        }
        if !parsed.call_refs.is_empty() {
            file_calls.insert(rel_path.clone(), parsed.call_refs.into_iter().collect());
        }

        let idx_file = IndexedFile {
            path: rel_path.clone(),
            lang: parsed.lang,
            sha256: sha256_val,
            lines: parsed.lines,
            symbols: parsed.symbols,
            imports: parsed.imports,
        };

        indexed_files.push(idx_file);
    }

    if existing_file_count > 5 && indexed_files.is_empty() {
        return Err("shrink-guard: refusing to overwrite graph.json with 0 files".to_string());
    }

    // Build edges
    let mut edges = Vec::new();

    // 1. imports edges
    let mut file_stems: HashMap<String, String> = HashMap::new();
    for f in &indexed_files {
        let p = Path::new(&f.path);
        if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
            file_stems.insert(stem.to_string(), f.path.clone());
        }
    }

    for f in &indexed_files {
        for imp in &f.imports {
            for (stem, target_path) in &file_stems {
                if f.path != *target_path && (imp.contains(stem) || imp.contains(&format!("/{stem}"))) {
                    edges.push(GraphEdge {
                        from: f.path.clone(),
                        to: target_path.clone(),
                        kind: "imports".to_string(),
                        confidence: "EXTRACTED".to_string(),
                        weight: 1.0,
                    });
                    break;
                }
            }
        }
    }

    // 2. calls edges (inferred) via O(1) symbol -> files index
    for f in &indexed_files {
        if let Some(calls) = file_calls.get(&f.path) {
            let mut seen_targets: HashSet<&str> = HashSet::new();
            for call in calls {
                let Some(targets) = symbol_to_files.get(call) else {
                    continue;
                };
                for target_path in targets {
                    if target_path == &f.path || !seen_targets.insert(target_path.as_str()) {
                        continue;
                    }
                    edges.push(GraphEdge {
                        from: f.path.clone(),
                        to: target_path.clone(),
                        kind: "calls".to_string(),
                        confidence: "INFERRED".to_string(),
                        weight: 0.5,
                    });
                }
            }
        }
    }

    // 3. cochange edges from git info
    let git_info = collect_git_info(root, max_commits);
    let indexed_set: HashSet<String> = indexed_files.iter().map(|f| f.path.clone()).collect();

    for (f1, f2, raw_w) in git_info.cochange {
        if indexed_set.contains(&f1) && indexed_set.contains(&f2) && f1 != f2 {
            let weight = raw_w.clamp(0.1, 0.8);
            edges.push(GraphEdge {
                from: f1,
                to: f2,
                kind: "cochange".to_string(),
                confidence: "EXTRACTED".to_string(),
                weight,
            });
        }
    }

    // Compute degree for god nodes
    let mut degree_map: HashMap<String, usize> = HashMap::new();
    for e in &edges {
        *degree_map.entry(e.from.clone()).or_insert(0) += 1;
        *degree_map.entry(e.to.clone()).or_insert(0) += 1;
    }

    let mut deg_vec: Vec<(String, usize)> = degree_map.into_iter().collect();
    deg_vec.sort_by(|a, b| b.1.cmp(&a.1));
    let god_nodes: Vec<String> = deg_vec.into_iter().take(10).map(|(p, _)| p).collect();

    // Compute communities by top-2 directory prefix
    let mut communities: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for f in &indexed_files {
        let parts: Vec<&str> = f.path.split('/').collect();
        let comm_key = if parts.len() >= 2 {
            format!("{}/{}", parts[0], parts[1])
        } else {
            ".".to_string()
        };
        communities.entry(comm_key).or_default().push(f.path.clone());
    }

    let graph_data = GraphData {
        head: git_info.head,
        files: indexed_files,
        edges,
        god_nodes,
        communities,
        rehashed: rehashed_count,
    };

    // Save files.cache
    new_cache_lines.sort();
    let cache_content = new_cache_lines.join("\n") + if new_cache_lines.is_empty() { "" } else { "\n" };
    write_atomic(&files_cache_path, cache_content.as_bytes())?;

    // Save graph.json
    save_graph(mem_dir, &graph_data)?;

    Ok(graph_data)
}

fn walk_dir_recursive(root: &Path, current: &Path, out: &mut Vec<(String, PathBuf)>) -> Result<(), String> {
    let entries = fs::read_dir(current).map_err(|e| format!("{}: {e}", tools::show(current)))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("{e}"))?;
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let path = entry.path();
        let name = match path.file_name().and_then(|n| n.to_str()) {
            Some(n) => n,
            None => continue,
        };

        if ft.is_dir() {
            if IGNORE_DIRS.contains(&name) || name.starts_with('.') {
                continue;
            }
            walk_dir_recursive(root, &path, out)?;
        } else if ft.is_file() {
            let rel = match path.strip_prefix(root) {
                Ok(r) => r.to_string_lossy().replace('\\', "/"),
                Err(_) => continue,
            };
            out.push((rel, path));
        }
    }
    Ok(())
}

pub fn save_graph(mem_dir: &Path, g: &GraphData) -> Result<(), String> {
    let mut json_path = mem_dir.to_path_buf();
    json_path.push("index");
    json_path.push("graph.json");

    let mut obj_map = BTreeMap::new();

    if let Some(ref h) = g.head {
        obj_map.insert("head".to_string(), pjson::Value::Str(h.clone()));
    } else {
        obj_map.insert("head".to_string(), pjson::Value::Null);
    }

    let mut files_arr = Vec::new();
    for f in &g.files {
        let mut f_obj = BTreeMap::new();
        f_obj.insert("path".to_string(), pjson::Value::Str(f.path.clone()));
        f_obj.insert("lang".to_string(), pjson::Value::Str(f.lang.clone()));
        f_obj.insert("sha256".to_string(), pjson::Value::Str(f.sha256.clone()));
        f_obj.insert("lines".to_string(), pjson::Value::Int(f.lines as i64));

        let mut syms_arr = Vec::new();
        for s in &f.symbols {
            let mut s_obj = BTreeMap::new();
            s_obj.insert("name".to_string(), pjson::Value::Str(s.name.clone()));
            s_obj.insert("kind".to_string(), pjson::Value::Str(s.kind.clone()));
            s_obj.insert("sig".to_string(), pjson::Value::Str(s.sig.clone()));
            s_obj.insert("line".to_string(), pjson::Value::Int(s.line as i64));
            syms_arr.push(pjson::Value::Obj(s_obj));
        }
        f_obj.insert("symbols".to_string(), pjson::Value::Arr(syms_arr));

        let imports_arr = f.imports.iter().map(|i| pjson::Value::Str(i.clone())).collect();
        f_obj.insert("imports".to_string(), pjson::Value::Arr(imports_arr));

        files_arr.push(pjson::Value::Obj(f_obj));
    }
    obj_map.insert("files".to_string(), pjson::Value::Arr(files_arr));

    let mut edges_arr = Vec::new();
    for e in &g.edges {
        let mut e_obj = BTreeMap::new();
        e_obj.insert("from".to_string(), pjson::Value::Str(e.from.clone()));
        e_obj.insert("to".to_string(), pjson::Value::Str(e.to.clone()));
        e_obj.insert("kind".to_string(), pjson::Value::Str(e.kind.clone()));
        e_obj.insert("confidence".to_string(), pjson::Value::Str(e.confidence.clone()));
        e_obj.insert("weight".to_string(), pjson::Value::Float(e.weight));
        edges_arr.push(pjson::Value::Obj(e_obj));
    }
    obj_map.insert("edges".to_string(), pjson::Value::Arr(edges_arr));

    let god_arr = g.god_nodes.iter().map(|n| pjson::Value::Str(n.clone())).collect();
    obj_map.insert("god_nodes".to_string(), pjson::Value::Arr(god_arr));

    let mut comm_obj = BTreeMap::new();
    for (k, v) in &g.communities {
        let v_arr: Vec<String> = v.to_vec();
        comm_obj.insert(k.clone(), pjson::strs(&v_arr));
    }
    obj_map.insert("communities".to_string(), pjson::Value::Obj(comm_obj));

    let root_val = pjson::Value::Obj(obj_map);
    let json_str = pjson::dumps(&root_val);

    write_atomic(&json_path, json_str.as_bytes())
}

pub fn load_graph(mem_dir: &Path) -> Result<GraphData, String> {
    let mut json_path = mem_dir.to_path_buf();
    json_path.push("index");
    json_path.push("graph.json");

    let content = fs::read_to_string(&json_path).map_err(|e| format!("{}: {e}", tools::show(&json_path)))?;
    let val = pjson::parse(&content)?;

    let obj = match val {
        pjson::Value::Obj(o) => o,
        _ => return Err("Invalid graph.json format: expected object".to_string()),
    };

    let head = match obj.get("head") {
        Some(pjson::Value::Str(s)) => Some(s.clone()),
        _ => None,
    };

    let mut files = Vec::new();
    if let Some(pjson::Value::Arr(f_arr)) = obj.get("files") {
        for f_val in f_arr {
            if let pjson::Value::Obj(f_obj) = f_val {
                let path = match f_obj.get("path") {
                    Some(pjson::Value::Str(s)) => s.clone(),
                    _ => continue,
                };
                let lang = match f_obj.get("lang") {
                    Some(pjson::Value::Str(s)) => s.clone(),
                    _ => "".to_string(),
                };
                let sha256 = match f_obj.get("sha256") {
                    Some(pjson::Value::Str(s)) => s.clone(),
                    _ => "".to_string(),
                };
                let lines = match f_obj.get("lines") {
                    Some(v) => v.as_int().unwrap_or(0) as usize,
                    _ => 0,
                };

                let mut symbols = Vec::new();
                if let Some(pjson::Value::Arr(s_arr)) = f_obj.get("symbols") {
                    for s_val in s_arr {
                        if let pjson::Value::Obj(s_obj) = s_val {
                            let name = match s_obj.get("name") {
                                Some(pjson::Value::Str(s)) => s.clone(),
                                _ => continue,
                            };
                            let kind = match s_obj.get("kind") {
                                Some(pjson::Value::Str(s)) => s.clone(),
                                _ => "".to_string(),
                            };
                            let sig = match s_obj.get("sig") {
                                Some(pjson::Value::Str(s)) => s.clone(),
                                _ => "".to_string(),
                            };
                            let line = match s_obj.get("line") {
                                Some(v) => v.as_int().unwrap_or(0) as usize,
                                _ => 0,
                            };
                            symbols.push(Symbol { name, kind, sig, line });
                        }
                    }
                }

                let mut imports = Vec::new();
                if let Some(pjson::Value::Arr(i_arr)) = f_obj.get("imports") {
                    for i_val in i_arr {
                        if let pjson::Value::Str(s) = i_val {
                            imports.push(s.clone());
                        }
                    }
                }

                files.push(IndexedFile {
                    path,
                    lang,
                    sha256,
                    lines,
                    symbols,
                    imports,
                });
            }
        }
    }

    let mut edges = Vec::new();
    if let Some(pjson::Value::Arr(e_arr)) = obj.get("edges") {
        for e_val in e_arr {
            if let pjson::Value::Obj(e_obj) = e_val {
                let from = match e_obj.get("from") {
                    Some(pjson::Value::Str(s)) => s.clone(),
                    _ => continue,
                };
                let to = match e_obj.get("to") {
                    Some(pjson::Value::Str(s)) => s.clone(),
                    _ => continue,
                };
                let kind = match e_obj.get("kind") {
                    Some(pjson::Value::Str(s)) => s.clone(),
                    _ => "".to_string(),
                };
                let confidence = match e_obj.get("confidence") {
                    Some(pjson::Value::Str(s)) => s.clone(),
                    _ => "".to_string(),
                };
                let weight = match e_obj.get("weight") {
                    Some(v) => v.as_f64().unwrap_or(1.0),
                    _ => 1.0,
                };
                edges.push(GraphEdge {
                    from,
                    to,
                    kind,
                    confidence,
                    weight,
                });
            }
        }
    }

    let mut god_nodes = Vec::new();
    if let Some(pjson::Value::Arr(g_arr)) = obj.get("god_nodes") {
        for g_val in g_arr {
            if let pjson::Value::Str(s) = g_val {
                god_nodes.push(s.clone());
            }
        }
    }

    let mut communities = BTreeMap::new();
    if let Some(pjson::Value::Obj(c_obj)) = obj.get("communities") {
        for (k, v_val) in c_obj {
            if let pjson::Value::Arr(v_arr) = v_val {
                let mut paths = Vec::new();
                for p_val in v_arr {
                    if let pjson::Value::Str(s) = p_val {
                        paths.push(s.clone());
                    }
                }
                communities.insert(k.clone(), paths);
            }
        }
    }

    Ok(GraphData {
        head,
        files,
        edges,
        god_nodes,
        communities,
        rehashed: 0,
    })
}

pub fn all_symbols_for_files(g: &GraphData, covers: &[String]) -> Vec<String> {
    let mut sym_set = HashSet::new();
    for f in &g.files {
        let matches = covers.iter().any(|c| f.path == *c || f.path.starts_with(c));
        if matches {
            for s in &f.symbols {
                sym_set.insert(s.name.clone());
            }
        }
    }
    let mut res: Vec<String> = sym_set.into_iter().collect();
    res.sort();
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_indexer_workflow() {
        let pid = std::process::id();
        let test_dir = tools::test_scratch_dir(&format!("pmem_indexer_test_{pid}"));
        let _ = fs::remove_dir_all(&test_dir);
        let _ = fs::create_dir_all(&test_dir);

        let src_dir = test_dir.join("src");
        let mem_dir = test_dir.join(".peridot");
        let _ = fs::create_dir_all(&src_dir);
        let _ = fs::create_dir_all(&mem_dir.join("index"));

        // Create normal file and secret files
        fs::write(src_dir.join("main.rs"), b"pub fn main_func() {}\n").unwrap();
        fs::write(test_dir.join(".env"), b"SECRET_KEY=12345\n").unwrap();
        fs::write(test_dir.join("id_rsa"), b"PRIVATE KEY\n").unwrap();

        // 1. First index run
        let g1 = index_repo(&test_dir, &mem_dir, 10).unwrap();
        assert!(g1.rehashed > 0);
        assert!(g1.files.iter().any(|f| f.path == "src/main.rs"));
        assert!(!g1.files.iter().any(|f| f.path.contains(".env")));
        assert!(!g1.files.iter().any(|f| f.path.contains("id_rsa")));

        // 2. Second unchanged index run (cached)
        let g2 = index_repo(&test_dir, &mem_dir, 10).unwrap();
        assert_eq!(g2.rehashed, 0);

        // 3. Save + Load graph round-trip
        save_graph(&mem_dir, &g1).unwrap();
        let g3 = load_graph(&mem_dir).unwrap();
        assert_eq!(g1.files.len(), g3.files.len());

        // 4. all_symbols_for_files
        let syms = all_symbols_for_files(&g1, &["src/main.rs".to_string()]);
        assert!(syms.contains(&"main_func".to_string()));

        let _ = fs::remove_dir_all(&test_dir);
    }
}
