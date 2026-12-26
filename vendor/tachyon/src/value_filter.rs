//! Optional build-time filters. Each scope has one effective rule, independent of flag order.
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use tachyon::build::Place;

pub struct Rule {
    cc: String,
    key: String,
    value: String,
    field: String,
    read: fn(&Place) -> &str,
    allow: HashSet<String>,
    exclude: HashSet<String>,
    kept: AtomicU64,
    excluded: AtomicU64,
}

pub fn parse(args: &[String]) -> Result<Vec<Rule>, String> {
    let mut rules: Vec<Rule> = Vec::new();
    for (i, flag) in args.iter().enumerate() {
        let allow = match flag.as_str() {
            "--allow-values" => true,
            "--exclude-values" => false,
            _ => continue,
        };
        let usage = || format!("{flag} needs <cc>:<key>:<value>:<field>=<file>");
        // Split off the path first: it can contain colons and equals signs.
        let (scope, path) = args.get(i + 1).and_then(|s| s.split_once('=')).ok_or_else(usage)?;
        let parts: Vec<_> = scope.split(':').collect();
        let &[cc, key, value, field] = parts.as_slice() else {
            return Err(usage());
        };
        let cc = cc.to_ascii_lowercase();
        if !super::is_safe_cc(&cc) || key.is_empty() || value.is_empty() || path.is_empty() {
            return Err(usage());
        }
        let read: fn(&Place) -> &str = match field {
            "name" => |p| p.names.first().map_or("", String::as_str),
            "postcode" => |p| &p.postcode,
            "city" => |p| &p.city,
            "street" => |p| &p.street,
            _ => return Err(format!("{flag}: unknown field '{field}', expected name, postcode, city or street")),
        };
        let rule = match rules.iter_mut().find(|r| r.cc == cc && r.key == key && r.value == value && r.field == field) {
            Some(r) => r,
            None => {
                rules.push(Rule {
                    cc,
                    key: key.into(),
                    value: value.into(),
                    field: field.into(),
                    read,
                    allow: HashSet::new(),
                    exclude: HashSet::new(),
                    kept: AtomicU64::new(0),
                    excluded: AtomicU64::new(0),
                });
                rules.last_mut().unwrap()
            }
        };
        let file = std::fs::read_to_string(path).map_err(|e| format!("{flag} {path}: {e}"))?;
        let mut lines =
            file.trim_start_matches('\u{feff}').lines().map(str::trim).filter(|s| !s.is_empty() && !s.starts_with('#')).peekable();
        if allow && lines.peek().is_none() {
            return Err(format!("{flag} {path}: empty allowlist"));
        }
        let set = if allow { &mut rule.allow } else { &mut rule.exclude };
        set.extend(lines.map(str::to_owned));
    }
    Ok(rules)
}

pub fn keep(rules: &[Rule], p: &Place) -> bool {
    let mut keep = true;
    // Count each applicable scope even when another field already rejected the feature.
    for r in rules {
        if r.cc != p.cc || r.key != p.key || r.value != p.value {
            continue;
        }
        let s = (r.read)(p);
        if (r.allow.is_empty() || r.allow.contains(s)) && !r.exclude.contains(s) {
            r.kept.fetch_add(1, Ordering::Relaxed);
        } else {
            r.excluded.fetch_add(1, Ordering::Relaxed);
            keep = false;
        }
    }
    keep
}

pub fn report(rules: &[Rule]) {
    for r in rules {
        eprintln!(
            "{}:{}:{}:{}: {} kept, {} excluded",
            r.cc,
            r.key,
            r.value,
            r.field,
            r.kept.load(Ordering::Relaxed),
            r.excluded.load(Ordering::Relaxed)
        );
    }
}
