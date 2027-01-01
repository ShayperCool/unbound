//! XML helpers shared by Android manifests, dependency descriptors and other build metadata.

pub(crate) fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

pub(crate) fn strip_xml_comments(xml: &str) -> String {
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        match rest[start + 4..].find("-->") {
            Some(end) => rest = &rest[start + 4 + end + 3..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

pub(crate) fn opening_tag_slice(element_xml: &str) -> &str {
    match element_xml.find('>') {
        Some(idx) => &element_xml[..=idx],
        None => element_xml,
    }
}

fn strip_outer_tag(element_xml: &str) -> String {
    let trimmed = element_xml.trim();
    let Some(open_end) = trimmed.find('>') else {
        return String::new();
    };
    if trimmed[..open_end].ends_with('/') {
        return String::new();
    }
    let Some(close_start) = trimmed.rfind("</") else {
        return String::new();
    };
    if close_start <= open_end {
        return String::new();
    }
    trimmed[open_end + 1..close_start].to_string()
}

pub(crate) fn inner_xml_text(element_xml: &str) -> String {
    strip_outer_tag(element_xml)
}

pub(super) fn extract_first_tag_text(xml: &str, tag: &str) -> Option<String> {
    let els = extract_xml_elements(xml, tag);
    els.first()
        .map(|e| inner_xml_text(e).trim().to_string())
        .filter(|s| !s.is_empty())
}

pub(crate) fn extract_xml_attrs(tag_header: &str) -> Vec<(String, String)> {
    let bytes = tag_header.as_bytes();
    let mut attrs = Vec::new();
    let mut i = 0;
    // Skip `<tagname`.
    while i < bytes.len() && bytes[i] != b'<' {
        i += 1;
    }
    if i < bytes.len() {
        i += 1;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'>'
            && bytes[i] != b'/'
        {
            i += 1;
        }
    }
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] == b'>' || bytes[i] == b'/' {
            break;
        }
        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'>'
            && bytes[i] != b'/'
        {
            i += 1;
        }
        let name = &tag_header[name_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let quote = bytes[i];
                i += 1;
                let val_start = i;
                while i < bytes.len() && bytes[i] != quote {
                    i += 1;
                }
                if !name.is_empty() {
                    attrs.push((name.to_string(), tag_header[val_start..i].to_string()));
                }
                if i < bytes.len() {
                    i += 1;
                }
            }
        }
    }
    attrs
}

pub(crate) fn extract_xml_attr(tag_header: &str, attr_name: &str) -> Option<String> {
    let bytes = tag_header.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if (i == 0 || bytes[i - 1].is_ascii_whitespace()) && tag_header[i..].starts_with(attr_name)
        {
            let mut j = i + attr_name.len();
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'=' {
                j += 1;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
                    let quote = bytes[j];
                    j += 1;
                    let val_start = j;
                    while j < bytes.len() && bytes[j] != quote {
                        j += 1;
                    }
                    return Some(tag_header[val_start..j].to_string());
                }
            }
        }
        i += 1;
    }
    None
}

/// Extracts all top-level occurrences of `<tag .../>` or `<tag ...>...</tag>` from `xml`.
pub(crate) fn extract_xml_elements(xml: &str, tag: &str) -> Vec<String> {
    let mut results = Vec::new();
    let open_pat = format!("<{tag}");
    let close_pat = format!("</{tag}>");
    let mut pos = 0;
    while let Some(rel) = xml[pos..].find(&open_pat) {
        let start = pos + rel;
        let after_name = start + open_pat.len();
        let next_ch = xml[after_name..].chars().next();
        if !matches!(next_ch, Some(' ' | '\t' | '\r' | '\n' | '/' | '>')) {
            pos = after_name;
            continue;
        }
        let Some(tag_close_rel) = find_tag_end(&xml[start..]) else {
            break;
        };
        let open_end = start + tag_close_rel;
        if xml[start..open_end].trim_end().ends_with('/') {
            results.push(xml[start..=open_end].to_string());
            pos = open_end + 1;
            continue;
        }
        // Match nested tags of the same name.
        let mut depth = 1usize;
        let mut scan = open_end + 1;
        while depth > 0 && scan < xml.len() {
            let next_open = xml[scan..].find(&open_pat).and_then(|o| {
                let abs = scan + o;
                let ch = xml[abs + open_pat.len()..].chars().next();
                matches!(ch, Some(' ' | '\t' | '\r' | '\n' | '/' | '>')).then_some(abs)
            });
            let next_close = xml[scan..].find(&close_pat).map(|c| scan + c);
            match (next_open, next_close) {
                (Some(o), Some(c)) if o < c => {
                    if let Some(e) = find_tag_end(&xml[o..]) {
                        if !xml[o..o + e].trim_end().ends_with('/') {
                            depth += 1;
                        }
                        scan = o + e + 1;
                    } else {
                        break;
                    }
                }
                (_, Some(c)) => {
                    depth -= 1;
                    scan = c + close_pat.len();
                }
                _ => break,
            }
        }
        if depth == 0 {
            results.push(xml[start..scan].to_string());
            pos = scan;
        } else {
            pos = open_end + 1;
        }
    }
    results
}

pub(super) fn find_tag_end(slice: &str) -> Option<usize> {
    let bytes = slice.as_bytes();
    let mut in_quote: Option<u8> = None;
    for (i, &b) in bytes.iter().enumerate() {
        match in_quote {
            Some(q) if b == q => in_quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => in_quote = Some(b),
            None if b == b'>' => return Some(i),
            None => {}
        }
    }
    None
}
