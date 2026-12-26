use std::collections::BTreeMap;

pub(super) struct Dep {
    pub(super) name: String,
    alias: String,
    pub(super) features: Vec<String>,
    pub(super) defaults: Option<bool>,
    from_workspace: bool,
}
pub(super) fn packages(lock: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut name = None;
    let mut version = None;
    let mut in_pkg = false;
    for line in lock.lines() {
        let line = strip_comment(line).trim().to_string();
        if line.starts_with("[[") {
            if in_pkg && let (Some(found), Some(ver)) = (name.take(), version.take()) {
                out.push((found, ver));
            }
            in_pkg = line == "[[package]]";
            name = None;
            version = None;
            continue;
        }
        if !in_pkg {
            continue;
        }
        if let Some(value) = line.strip_prefix("name") {
            name = assignment(value).and_then(|item| scalar(&item));
        } else if let Some(value) = line.strip_prefix("version") {
            version = assignment(value).and_then(|item| scalar(&item));
        }
    }
    if in_pkg && let (Some(found), Some(ver)) = (name, version) {
        out.push((found, ver));
    }
    out
}

fn assignment(text: &str) -> Option<String> {
    let text = text.trim();
    let rest = text.strip_prefix('=')?.trim();
    if rest.is_empty() {
        None
    } else {
        Some(rest.to_string())
    }
}
pub(super) fn allowlist(agents: &str) -> BTreeMap<String, Vec<String>> {
    let mut table = BTreeMap::new();
    for line in agents.lines() {
        let line = line.trim();
        if !line.starts_with('|') {
            continue;
        }
        let cells: Vec<&str> = line.split('|').map(str::trim).collect();
        if cells.len() < 5 {
            continue;
        }
        let crate_cell = cells[1];
        if crate_cell.is_empty() || crate_cell == "Crate" || crate_cell.starts_with('-') {
            continue;
        }
        let features = feature_tokens(cells[3]);
        for name in cell_names(crate_cell) {
            table.insert(name, features.clone());
        }
    }
    table
}

fn cell_names(cell: &str) -> Vec<String> {
    cell.split(" / ")
        .map(|part| part.trim().trim_matches('`').trim().to_string())
        .filter(|part| !part.is_empty())
        .collect()
}

fn feature_tokens(cell: &str) -> Vec<String> {
    cell.split(|ch: char| ch == ',' || ch == '/' || ch.is_whitespace())
        .map(|part| part.trim().trim_matches('`').trim())
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect()
}
pub(super) fn direct_deps_with(manifest: &str, aliases: &BTreeMap<String, String>) -> Vec<Dep> {
    let lines: Vec<&str> = manifest.lines().collect();
    let mut deps = Vec::new();
    let mut table: Option<BTreeMap<String, Dep>> = None;
    let mut one: Option<Dep> = None;
    let mut from_workspace = false;
    let mut index = 0;
    while index < lines.len() {
        let trimmed = strip_comment(lines[index]).trim().to_string();
        if trimmed.is_empty() {
            index += 1;
            continue;
        }
        if is_header(&trimmed) {
            flush(&mut table, &mut one, &mut deps);
            (table, one, from_workspace) = open_header(&trimmed);
            index += 1;
            continue;
        }
        let mut buf = trimmed;
        index += 1;
        while !balanced(&buf) && index < lines.len() {
            buf.push(' ');
            buf.push_str(strip_comment(lines[index]).trim());
            index += 1;
        }
        let Some((key, value)) = buf.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        if key.is_empty() {
            continue;
        }
        if let Some(map) = &mut table {
            record_map(map, key, value, aliases, from_workspace);
        } else if let Some(dep) = &mut one {
            record_one(dep, key, value, aliases);
        }
    }
    flush(&mut table, &mut one, &mut deps);
    deps
}

pub(super) fn workspace_aliases(manifest: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for dep in direct_deps_with(manifest, &BTreeMap::new()) {
        if dep.from_workspace {
            map.insert(dep.alias, dep.name);
        }
    }
    map
}

fn flush(table: &mut Option<BTreeMap<String, Dep>>, one: &mut Option<Dep>, deps: &mut Vec<Dep>) {
    if let Some(map) = table.take() {
        deps.extend(map.into_values());
    }
    if let Some(dep) = one.take() {
        deps.push(dep);
    }
}

fn is_header(line: &str) -> bool {
    if !line.starts_with('[') || !line.ends_with(']') {
        return false;
    }
    let mut quote = 0u8;
    for byte in line.bytes() {
        if quote != 0 {
            if byte == quote {
                quote = 0;
            }
            continue;
        }
        if byte == b'"' || byte == b'\'' {
            quote = byte;
            continue;
        }
        if byte == b'=' {
            return false;
        }
    }
    quote == 0
}

fn open_header(header: &str) -> (Option<BTreeMap<String, Dep>>, Option<Dep>, bool) {
    let inner = header
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim();
    let segs = segments(inner);
    let workspace = segs.first().is_some_and(|seg| seg == "workspace");
    let Some(at) = segs.iter().position(|seg| {
        matches!(
            seg.as_str(),
            "dependencies" | "dev-dependencies" | "build-dependencies"
        )
    }) else {
        return (None, None, false);
    };
    if at + 1 == segs.len() {
        (Some(BTreeMap::new()), None, workspace)
    } else {
        let name = segs[at + 1].clone();
        (
            None,
            Some(Dep {
                name: name.clone(),
                alias: name,
                features: Vec::new(),
                defaults: None,
                from_workspace: workspace,
            }),
            workspace,
        )
    }
}

fn segments(inner: &str) -> Vec<String> {
    let mut segs = Vec::new();
    let mut cur = String::new();
    let mut quote = 0u8;
    for byte in inner.bytes() {
        if quote != 0 {
            if byte == quote {
                quote = 0;
            } else {
                cur.push(byte as char);
            }
            continue;
        }
        if byte == b'"' || byte == b'\'' {
            quote = byte;
            continue;
        }
        if byte == b'.' {
            let part = cur.trim().to_string();
            if !part.is_empty() {
                segs.push(part);
            }
            cur.clear();
            continue;
        }
        cur.push(byte as char);
    }
    let part = cur.trim().to_string();
    if !part.is_empty() {
        segs.push(part);
    }
    segs
}

fn record_map(
    map: &mut BTreeMap<String, Dep>,
    key: &str,
    value: &str,
    aliases: &BTreeMap<String, String>,
    from_workspace: bool,
) {
    let (base, rest) = match key.split_once('.') {
        Some((base, rest)) => (unquote(base.trim()), Some(rest.trim())),
        None => (unquote(key.trim()), None),
    };
    if base.is_empty() {
        return;
    }
    let dep = map.entry(base.clone()).or_insert(Dep {
        name: base.clone(),
        alias: base,
        features: Vec::new(),
        defaults: None,
        from_workspace,
    });
    match rest {
        Some("package") => {
            if let Some(name) = scalar(value) {
                dep.name = name;
            }
        }
        Some("workspace") => inherit_alias(dep, value, aliases),
        Some("features") => dep.features = array_tokens(value),
        Some("default-features") => dep.defaults = parse_bool(value),
        Some(_) => {}
        None => apply_inline(dep, value, aliases),
    }
}

fn record_one(dep: &mut Dep, key: &str, value: &str, aliases: &BTreeMap<String, String>) {
    match key {
        "package" => {
            if let Some(name) = scalar(value) {
                dep.name = name;
            }
        }
        "workspace" => inherit_alias(dep, value, aliases),
        "features" => dep.features = array_tokens(value),
        "default-features" => dep.defaults = parse_bool(value),
        _ => {}
    }
}

fn inherit_alias(dep: &mut Dep, value: &str, aliases: &BTreeMap<String, String>) {
    if parse_bool(value) == Some(true)
        && dep.name == dep.alias
        && let Some(real) = aliases.get(&dep.alias)
    {
        dep.name = real.clone();
    }
}

fn apply_inline(dep: &mut Dep, value: &str, aliases: &BTreeMap<String, String>) {
    if let Some(name) = field_rest(value, "package").and_then(scalar) {
        dep.name = name;
    } else if field_rest(value, "workspace").and_then(parse_bool) == Some(true) {
        inherit_alias(dep, "true", aliases);
    }
    if let Some(rest) = field_rest(value, "features")
        && rest.starts_with('[')
    {
        dep.features = array_tokens(rest);
    }
    if let Some(flag) = field_rest(value, "default-features").and_then(parse_bool) {
        dep.defaults = Some(flag);
    }
}

fn field_rest<'a>(value: &'a str, field: &str) -> Option<&'a str> {
    let bytes = value.as_bytes();
    let needle = field.as_bytes();
    if needle.is_empty() {
        return None;
    }
    let mut index = 0;
    while index + needle.len() < bytes.len() {
        if bytes[index..].starts_with(needle) {
            let before = index == 0 || !name_byte(bytes[index - 1]);
            let after = index + needle.len();
            let boundary = matches!(bytes[after], b'=' | b' ' | b'\t');
            if before && boundary {
                let rest = value[after..].trim_start();
                if let Some(rest) = rest.strip_prefix('=') {
                    return Some(rest.trim_start());
                }
            }
        }
        index += 1;
    }
    None
}

fn name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
}

fn array_tokens(value: &str) -> Vec<String> {
    let Some(start) = value.find('[') else {
        return Vec::new();
    };
    let mut depth = 0i32;
    let bytes = value.as_bytes();
    let mut end = start;
    while end < bytes.len() {
        match bytes[end] {
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    return value[start + 1..end]
                        .split(',')
                        .filter_map(scalar)
                        .collect();
                }
            }
            _ => {}
        }
        end += 1;
    }
    Vec::new()
}

fn parse_bool(value: &str) -> Option<bool> {
    match scalar(value).as_deref() {
        Some("true") => Some(true),
        Some("false") => Some(false),
        _ => None,
    }
}

fn scalar(value: &str) -> Option<String> {
    let value = value.trim().trim_end_matches(',').trim();
    if value.is_empty() {
        return None;
    }
    let bytes = value.as_bytes();
    if bytes[0] == b'"' || bytes[0] == b'\'' {
        return quoted_content(value);
    }
    let end = value.find([',', '}', ']']).unwrap_or(value.len());
    let token = value[..end].trim();
    if token.is_empty() {
        None
    } else {
        Some(token.to_string())
    }
}

fn quoted_content(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let quote = bytes[0];
    let mut out = String::new();
    let mut index = 1;
    while index < bytes.len() {
        if bytes[index] == b'\\' && quote == b'"' {
            index += 1;
            let esc = *bytes.get(index)?;
            out.push(esc as char);
            index += 1;
            continue;
        }
        if bytes[index] == quote {
            return Some(out);
        }
        out.push(bytes[index] as char);
        index += 1;
    }
    None
}

fn unquote(text: &str) -> String {
    scalar(text).unwrap_or_default()
}

fn balanced(text: &str) -> bool {
    let mut brace = 0i32;
    let mut bracket = 0i32;
    let mut quote = 0u8;
    for byte in text.bytes() {
        if quote != 0 {
            if byte == quote {
                quote = 0;
            }
            continue;
        }
        match byte {
            b'"' | b'\'' => quote = byte,
            b'{' => brace += 1,
            b'}' => brace -= 1,
            b'[' => bracket += 1,
            b']' => bracket -= 1,
            _ => {}
        }
    }
    brace == 0 && bracket == 0
}

fn strip_comment(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut quote = 0u8;
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if quote != 0 {
            if byte == quote {
                quote = 0;
            }
            index += 1;
            continue;
        }
        if byte == b'"' || byte == b'\'' {
            quote = byte;
            index += 1;
            continue;
        }
        if byte == b'#' {
            return line[..index].to_string();
        }
        index += 1;
    }
    line.to_string()
}
