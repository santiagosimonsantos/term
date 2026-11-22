use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use term_core::{Color, ThemeValue};

const BUILTIN_BASE: &str = include_str!("../../../themes/base.toml");
const BUILTIN_NOCTURNO: &str = include_str!("../../../themes/nocturno.toml");
const BUILTIN_PAPEL: &str = include_str!("../../../themes/papel.toml");

pub(crate) fn load_theme_values(
    dir: &Path,
    name: &str,
    fallback: Option<&HashMap<String, ThemeValue>>,
    errors: &mut Vec<String>,
) -> HashMap<String, ThemeValue> {
    let base_tokens = load_base_tokens(dir);
    let mut visited = HashSet::new();
    let mut invalid_keys = HashSet::new();
    let mut fatal = false;
    let mut resolved = resolve_theme(
        dir,
        name,
        &mut visited,
        &mut invalid_keys,
        &mut fatal,
        errors,
    );

    if fatal && let Some(prev) = fallback {
        resolved = prev.clone();
    } else {
        for key in &invalid_keys {
            if let Some(prev_val) = fallback.and_then(|f| f.get(key).copied()) {
                resolved.insert(key.clone(), prev_val);
            } else if !resolved.contains_key(key)
                && let Some(base_val) = base_tokens.get(key).copied()
            {
                resolved.insert(key.clone(), base_val);
            }
        }
    }

    let mut missing = Vec::new();
    for (k, v) in &base_tokens {
        if !resolved.contains_key(k) {
            missing.push(k.clone());
            let fill = fallback.and_then(|f| f.get(k).copied()).unwrap_or(*v);
            resolved.insert(k.clone(), fill);
        }
    }

    if !missing.is_empty() && !fatal {
        missing.sort();
        errors.push(format!(
            "theme '{name}': missing {} token(s) (e.g. '{}')",
            missing.len(),
            missing[0]
        ));
    }

    resolved
}

fn load_base_tokens(dir: &Path) -> HashMap<String, ThemeValue> {
    let mut ignore_errors = Vec::new();
    let mut ignore_invalid = HashSet::new();
    if let Some(text) = read_theme_disk(dir, "base", &mut ignore_errors)
        && let Ok(table) = toml::from_str::<toml::Table>(&text)
    {
        let mut map = HashMap::new();
        flatten_table(
            "",
            &table,
            "base",
            &mut map,
            &mut ignore_invalid,
            &mut ignore_errors,
        );
        if !map.is_empty() {
            return map;
        }
    }
    let table: toml::Table = toml::from_str(BUILTIN_BASE).expect("valid builtin base.toml");
    let mut map = HashMap::new();
    flatten_table(
        "",
        &table,
        "base",
        &mut map,
        &mut ignore_invalid,
        &mut ignore_errors,
    );
    map
}

fn resolve_theme(
    dir: &Path,
    name: &str,
    visited: &mut HashSet<String>,
    invalid_keys: &mut HashSet<String>,
    fatal: &mut bool,
    errors: &mut Vec<String>,
) -> HashMap<String, ThemeValue> {
    if !visited.insert(name.to_string()) {
        errors.push(format!("theme cycle detected at '{name}'"));
        *fatal = true;
        return HashMap::new();
    }

    let Some(text) = read_theme_source(dir, name, errors) else {
        *fatal = true;
        return HashMap::new();
    };
    let table: toml::Table = match toml::from_str(&text) {
        Ok(t) => t,
        Err(e) => {
            errors.push(format!("theme '{name}': {e}"));
            *fatal = true;
            return HashMap::new();
        }
    };

    let mut values = match table.get("extends") {
        Some(toml::Value::String(parent)) => {
            resolve_theme(dir, parent, visited, invalid_keys, fatal, errors)
        }
        Some(_) => {
            errors.push(format!("theme '{name}': 'extends' must be a string"));
            HashMap::new()
        }
        None => HashMap::new(),
    };

    flatten_table("", &table, name, &mut values, invalid_keys, errors);
    values
}

fn read_theme_disk(dir: &Path, name: &str, errors: &mut Vec<String>) -> Option<String> {
    let path = dir.join("themes").join(format!("{name}.toml"));
    match fs::read_to_string(&path) {
        Ok(t) => Some(t),
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => {
            errors.push(format!("{}: {e}", path.display()));
            None
        }
    }
}

fn read_theme_source(dir: &Path, name: &str, errors: &mut Vec<String>) -> Option<String> {
    let before = errors.len();
    if let Some(t) = read_theme_disk(dir, name, errors) {
        return Some(t);
    }
    if errors.len() > before {
        return None;
    }
    match name {
        "base" => Some(BUILTIN_BASE.to_string()),
        "nocturno" => Some(BUILTIN_NOCTURNO.to_string()),
        "papel" => Some(BUILTIN_PAPEL.to_string()),
        _ => {
            errors.push(format!("theme '{name}' not found"));
            None
        }
    }
}

fn flatten_table(
    prefix: &str,
    table: &toml::Table,
    theme_name: &str,
    out: &mut HashMap<String, ThemeValue>,
    invalid_keys: &mut HashSet<String>,
    errors: &mut Vec<String>,
) {
    for (k, v) in table {
        if prefix.is_empty() && k == "extends" {
            continue;
        }
        let key = if prefix.is_empty() {
            k.clone()
        } else {
            format!("{prefix}.{k}")
        };
        flatten_value(&key, v, theme_name, out, invalid_keys, errors);
    }
}

fn flatten_value(
    key: &str,
    val: &toml::Value,
    theme_name: &str,
    out: &mut HashMap<String, ThemeValue>,
    invalid_keys: &mut HashSet<String>,
    errors: &mut Vec<String>,
) {
    match val {
        toml::Value::Table(t) => flatten_table(key, t, theme_name, out, invalid_keys, errors),
        toml::Value::Array(arr) => {
            for (i, item) in arr.iter().enumerate() {
                flatten_value(
                    &format!("{key}.{i}"),
                    item,
                    theme_name,
                    out,
                    invalid_keys,
                    errors,
                );
            }
        }
        toml::Value::String(s) => match Color::from_hex(s) {
            Some(c) => {
                invalid_keys.remove(key);
                out.insert(key.to_string(), ThemeValue::Color(c));
            }
            None => {
                invalid_keys.insert(key.to_string());
                errors.push(format!(
                    "theme '{theme_name}': invalid color '{s}' for '{key}'"
                ));
            }
        },
        toml::Value::Integer(n) => {
            invalid_keys.remove(key);
            out.insert(key.to_string(), ThemeValue::Number(*n as f32));
        }
        toml::Value::Float(n) if n.is_finite() => {
            invalid_keys.remove(key);
            out.insert(key.to_string(), ThemeValue::Number(*n as f32));
        }
        _ => {
            invalid_keys.insert(key.to_string());
            errors.push(format!(
                "theme '{theme_name}': unsupported value for '{key}'"
            ));
        }
    }
}
