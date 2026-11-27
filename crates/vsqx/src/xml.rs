//! Minimal zero-dependency XML tree parser supporting CDATA, attributes, and entities.

use v3_core::V3Error;

/// An XML element node with attributes, concatenated text/CDATA content, and child elements.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlElement {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub text: String,
    pub children: Vec<XmlElement>,
}

impl XmlElement {
    pub fn attr(&self, key: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    pub fn child(&self, name: &str) -> Option<&XmlElement> {
        self.children.iter().find(|c| c.name == name)
    }

    pub fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a XmlElement> {
        self.children.iter().filter(move |c| c.name == name)
    }

    pub fn child_text(&self, name: &str) -> Option<&str> {
        self.child(name).map(|c| c.text.as_str())
    }

    pub fn child_text_any(&self, names: &[&str]) -> Option<&str> {
        for &n in names {
            if let Some(c) = self.child(n) {
                return Some(c.text.as_str());
            }
        }
        None
    }
}

/// Parse an XML document into its root [`XmlElement`].
pub fn parse_xml(input: &str) -> Result<XmlElement, V3Error> {
    let mut parser = Parser {
        src_str: input,
        src: input.as_bytes(),
        pos: 0,
    };
    parser.skip_prolog()?;
    parser.parse_element()
}

struct Parser<'a> {
    src_str: &'a str,
    src: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    #[inline]
    fn rest(&self) -> &'a str {
        // Safe because `src_str` is already valid UTF-8 and we only advance on char boundaries.
        &self.src_str[self.pos..]
    }

    fn starts_with(&self, s: &str) -> bool {
        self.src[self.pos..].starts_with(s.as_bytes())
    }

    fn skip_ws(&mut self) {
        while self.pos < self.src.len() && self.src[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn skip_prolog(&mut self) -> Result<(), V3Error> {
        // Skip optional UTF-8 BOM
        if self.src.starts_with(&[0xEF, 0xBB, 0xBF]) {
            self.pos += 3;
        }
        loop {
            self.skip_ws();
            if self.starts_with("<?") {
                let end = self
                    .rest()
                    .find("?>")
                    .ok_or_else(|| V3Error::InvalidFormat("unterminated XML PI".into()))?;
                self.pos += end + 2;
            } else if self.starts_with("<!--") {
                let end = self
                    .rest()
                    .find("-->")
                    .ok_or_else(|| V3Error::InvalidFormat("unterminated XML comment".into()))?;
                self.pos += end + 3;
            } else if self.starts_with("<!DOCTYPE") {
                let end = self
                    .rest()
                    .find('>')
                    .ok_or_else(|| V3Error::InvalidFormat("unterminated DOCTYPE".into()))?;
                self.pos += end + 1;
            } else {
                break;
            }
        }
        Ok(())
    }

    fn parse_name(&mut self) -> Result<String, V3Error> {
        let start = self.pos;
        while self.pos < self.src.len() {
            let b = self.src[self.pos];
            if b.is_ascii_whitespace() || matches!(b, b'>' | b'/' | b'=' | b'<' | b'"' | b'\'') {
                break;
            }
            self.pos += 1;
        }
        if self.pos == start {
            return Err(V3Error::InvalidFormat(format!(
                "expected XML name at byte {}",
                self.pos
            )));
        }
        Ok(std::str::from_utf8(&self.src[start..self.pos])
            .map_err(|e| V3Error::InvalidFormat(e.to_string()))?
            .to_string())
    }

    fn parse_attr_value(&mut self) -> Result<String, V3Error> {
        self.skip_ws();
        if self.pos >= self.src.len() {
            return Err(V3Error::InvalidFormat("unexpected EOF in attribute".into()));
        }
        let quote = self.src[self.pos];
        if quote != b'"' && quote != b'\'' {
            return Err(V3Error::InvalidFormat(format!(
                "expected quote in attribute at byte {}",
                self.pos
            )));
        }
        self.pos += 1;
        let start = self.pos;
        while self.pos < self.src.len() && self.src[self.pos] != quote {
            self.pos += 1;
        }
        if self.pos >= self.src.len() {
            return Err(V3Error::InvalidFormat("unterminated attribute value".into()));
        }
        let raw = std::str::from_utf8(&self.src[start..self.pos])
            .map_err(|e| V3Error::InvalidFormat(e.to_string()))?;
        self.pos += 1; // closing quote
        Ok(unescape_entities(raw))
    }

    fn parse_element(&mut self) -> Result<XmlElement, V3Error> {
        self.skip_ws();
        if !self.starts_with("<") {
            return Err(V3Error::InvalidFormat(format!(
                "expected '<' at byte {}",
                self.pos
            )));
        }
        self.pos += 1;
        let name = self.parse_name()?;
        let mut attrs = Vec::new();
        let mut self_closing = false;

        loop {
            self.skip_ws();
            if self.starts_with("/>") {
                self.pos += 2;
                self_closing = true;
                break;
            }
            if self.starts_with(">") {
                self.pos += 1;
                break;
            }
            let key = self.parse_name()?;
            self.skip_ws();
            if !self.starts_with("=") {
                return Err(V3Error::InvalidFormat(format!(
                    "expected '=' after attribute {key} at byte {}",
                    self.pos
                )));
            }
            self.pos += 1;
            let val = self.parse_attr_value()?;
            attrs.push((key, val));
        }

        let mut text = String::new();
        let mut children = Vec::new();
        if self_closing {
            return Ok(XmlElement {
                name,
                attrs,
                text,
                children,
            });
        }

        loop {
            if self.pos >= self.src.len() {
                return Err(V3Error::InvalidFormat(format!(
                    "unclosed element <{name}>"
                )));
            }
            if self.starts_with("</") {
                self.pos += 2;
                let close_name = self.parse_name()?;
                self.skip_ws();
                if !self.starts_with(">") {
                    return Err(V3Error::InvalidFormat(format!(
                        "expected '>' closing </{close_name}>"
                    )));
                }
                self.pos += 1;
                if close_name != name {
                    return Err(V3Error::InvalidFormat(format!(
                        "mismatched closing tag </{close_name}> for <{name}>"
                    )));
                }
                break;
            } else if self.starts_with("<![CDATA[") {
                self.pos += 9;
                let end = self
                    .rest()
                    .find("]]>")
                    .ok_or_else(|| V3Error::InvalidFormat("unterminated CDATA section".into()))?;
                let cdata = &self.rest()[..end];
                text.push_str(cdata);
                self.pos += end + 3;
            } else if self.starts_with("<!--") {
                let end = self
                    .rest()
                    .find("-->")
                    .ok_or_else(|| V3Error::InvalidFormat("unterminated comment".into()))?;
                self.pos += end + 3;
            } else if self.starts_with("<") {
                children.push(self.parse_element()?);
            } else {
                let next_lt = self.rest().find('<').unwrap_or(self.src.len() - self.pos);
                let raw = &self.rest()[..next_lt];
                if !raw.trim().is_empty() || !children.is_empty() {
                    text.push_str(&unescape_entities(raw));
                }
                self.pos += next_lt;
            }
        }

        if children.is_empty() {
            text = text.trim().to_string();
        } else {
            text.clear();
        }

        Ok(XmlElement {
            name,
            attrs,
            text,
            children,
        })
    }
}

fn unescape_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    let bytes = s.as_bytes();
    while i < bytes.len() {
        if bytes[i] == b'&'
            && let Some(rel_semi) = s[i..].find(';')
        {
            let entity = &s[i + 1..i + rel_semi];
            let replacement = match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                    u32::from_str_radix(&entity[2..], 16)
                        .ok()
                        .and_then(char::from_u32)
                }
                _ if entity.starts_with('#') => entity[1..].parse::<u32>().ok().and_then(char::from_u32),
                _ => None,
            };
            if let Some(ch) = replacement {
                out.push(ch);
                i += rel_semi + 1;
                continue;
            }
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cdata_attrs_and_entities() {
        let doc = r#"<?xml version="1.0" encoding="UTF-8"?>
        <vsq3><note><phnms lock="1"><![CDATA[4 a]]></phnms><lyric>a &amp; b</lyric></note></vsq3>"#;
        let root = parse_xml(doc).unwrap();
        assert_eq!(root.name, "vsq3");
        let note = root.child("note").unwrap();
        let ph = note.child("phnms").unwrap();
        assert_eq!(ph.attr("lock"), Some("1"));
        assert_eq!(ph.text, "4 a");
        assert_eq!(note.child_text("lyric"), Some("a & b"));
    }
}
