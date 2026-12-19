//! Compile-time template parsing. Mirrors `ParsedTemplate::parse` in the
//! abstractions crate, but rejects malformed templates instead of keeping
//! them as literal text.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hole {
    pub name: (u32, u32),
    pub name_text: String,
    pub alignment: i32,
    pub format: Option<(u32, u32)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Segment {
    Literal(u32, u32),
    Hole(u16),
}

#[derive(Debug, Default)]
pub struct Template {
    pub holes: Vec<Hole>,
    pub segments: Vec<Segment>,
}

pub fn parse(text: &str) -> Result<Template, String> {
    let bytes = text.as_bytes();
    let mut t = Template::default();
    let mut literal_start = 0usize;
    let mut i = 0usize;
    let push_literal = |t: &mut Template, s: usize, e: usize| {
        if e > s {
            t.segments.push(Segment::Literal(s as u32, e as u32));
        }
    };
    while i < bytes.len() {
        match bytes[i] {
            b'{' if bytes.get(i + 1) == Some(&b'{') => {
                push_literal(&mut t, literal_start, i + 1);
                i += 2;
                literal_start = i;
            }
            b'}' if bytes.get(i + 1) == Some(&b'}') => {
                push_literal(&mut t, literal_start, i + 1);
                i += 2;
                literal_start = i;
            }
            b'}' => return Err(format!("unmatched `}}` at byte {i}; write `}}}}` for a literal brace")),
            b'{' => {
                let close = match text[i + 1..].find(['}', '{']) {
                    Some(c) if bytes[c + i + 1] == b'}' => c + i + 1,
                    _ => return Err(format!("unclosed `{{` at byte {i}; write `{{{{` for a literal brace")),
                };
                let hole = parse_hole(text, i + 1, close)?;
                if t.holes.len() >= u16::MAX as usize {
                    return Err("too many holes".into());
                }
                push_literal(&mut t, literal_start, i);
                t.segments.push(Segment::Hole(t.holes.len() as u16));
                t.holes.push(hole);
                i = close + 1;
                literal_start = i;
            }
            _ => i += 1,
        }
    }
    push_literal(&mut t, literal_start, bytes.len());
    Ok(t)
}

fn parse_hole(text: &str, start: usize, end: usize) -> Result<Hole, String> {
    let inner = &text[start..end];
    let format_at = inner.find(':');
    let head_end = format_at.unwrap_or(inner.len());
    let align_at = inner[..head_end].find(',');
    let name_end = align_at.unwrap_or(head_end);
    let name = inner[..name_end].trim();
    if name.is_empty() {
        return Err(format!("empty hole `{{{inner}}}`: holes need a name, like `{{OrderId}}`"));
    }
    let name_start = start + inner[..name_end].find(name).unwrap_or(0);
    let alignment = match align_at {
        Some(a) => {
            let raw = inner[a + 1..head_end].trim();
            raw.parse::<i32>().map_err(|_| format!("invalid alignment `{raw}` in `{{{inner}}}`"))?
        }
        None => 0,
    };
    let format = format_at.map(|f| ((start + f + 1) as u32, end as u32));
    Ok(Hole {
        name: (name_start as u32, (name_start + name.len()) as u32),
        name_text: name.to_owned(),
        alignment,
        format,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_rejects() {
        let t = parse("a {B,-3:F2} {{c}} {D}").unwrap();
        assert_eq!(t.holes.len(), 2);
        assert_eq!(t.holes[0].name_text, "B");
        assert_eq!(t.holes[0].alignment, -3);
        assert_eq!(t.segments.len(), 6);
        assert!(parse("a { b").is_err());
        assert!(parse("a } b").is_err());
        assert!(parse("{}").is_err());
        assert!(parse("{A,x}").is_err());
        assert!(parse("{ A }").is_ok());
    }
}
