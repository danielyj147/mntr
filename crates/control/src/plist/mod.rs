use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Dict(BTreeMap<String, Value>),
    Array(Vec<Value>),
    String(String),
    Integer(i64),
    Bool(bool),
    Other,
}

impl Value {
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Dict(map) => map.get(key),
            _ => None,
        }
    }

    pub fn text(&self, key: &str) -> Option<&str> {
        match self.get(key)? {
            Value::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn integer(&self, key: &str) -> Option<i64> {
        match self.get(key)? {
            Value::Integer(i) => Some(*i),
            _ => None,
        }
    }

    pub fn flag(&self, key: &str) -> Option<bool> {
        match self.get(key)? {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn items(&self, key: &str) -> &[Value] {
        match self.get(key) {
            Some(Value::Array(items)) => items,
            _ => &[],
        }
    }
}

pub fn parse(xml: &str) -> Result<Value, String> {
    let mut tokens = Tokens { rest: xml };
    loop {
        match tokens.next().ok_or("plist has no root value")? {
            Token::Open("plist") => break,
            _ => continue,
        }
    }
    let first = tokens.next().ok_or("empty plist")?;
    value(first, &mut tokens)
}

enum Token<'a> {
    Open(&'a str),
    Close(&'a str),
    Empty(&'a str),
    Text(&'a str),
}

struct Tokens<'a> {
    rest: &'a str,
}

impl<'a> Iterator for Tokens<'a> {
    type Item = Token<'a>;

    fn next(&mut self) -> Option<Token<'a>> {
        loop {
            if self.rest.is_empty() {
                return None;
            }
            if !self.rest.starts_with('<') {
                let end = self.rest.find('<').unwrap_or(self.rest.len());
                let text = &self.rest[..end];
                self.rest = &self.rest[end..];
                if text.trim().is_empty() {
                    continue;
                }
                return Some(Token::Text(text));
            }
            let end = self.rest.find('>')?;
            let tag = &self.rest[1..end];
            self.rest = &self.rest[end + 1..];
            if tag.starts_with('?') || tag.starts_with('!') {
                continue;
            }
            let name = tag.trim_end_matches('/').split_whitespace().next().unwrap_or("");
            return Some(match (tag.strip_prefix('/'), tag.ends_with('/')) {
                (Some(closed), _) => Token::Close(closed.trim()),
                (None, true) => Token::Empty(name),
                (None, false) => Token::Open(name),
            });
        }
    }
}

fn value<'a>(token: Token<'a>, tokens: &mut Tokens<'a>) -> Result<Value, String> {
    match token {
        Token::Empty("true") => Ok(Value::Bool(true)),
        Token::Empty("false") => Ok(Value::Bool(false)),
        Token::Empty("string") => Ok(Value::String(String::new())),
        Token::Empty("dict") => Ok(Value::Dict(BTreeMap::new())),
        Token::Empty("array") => Ok(Value::Array(Vec::new())),
        Token::Empty(_) => Ok(Value::Other),
        Token::Open("dict") => dict(tokens),
        Token::Open("array") => array(tokens),
        Token::Open(name) => {
            let text = leaf(name, tokens)?;
            Ok(match name {
                "string" => Value::String(unescape(&text)),
                "integer" => Value::Integer(text.trim().parse().map_err(|e| format!("integer {text:?}: {e}"))?),
                _ => Value::Other,
            })
        }
        Token::Close(name) => Err(format!("unexpected </{name}>")),
        Token::Text(text) => Err(format!("unexpected text {text:?}")),
    }
}

fn leaf(name: &str, tokens: &mut Tokens) -> Result<String, String> {
    let mut text = String::new();
    loop {
        match tokens.next().ok_or_else(|| format!("unterminated <{name}>"))? {
            Token::Text(t) => text.push_str(t),
            Token::Close(closed) if closed == name => return Ok(text),
            _ => return Err(format!("unexpected markup inside <{name}>")),
        }
    }
}

fn dict(tokens: &mut Tokens) -> Result<Value, String> {
    let mut map = BTreeMap::new();
    loop {
        match tokens.next().ok_or("unterminated <dict>")? {
            Token::Close("dict") => return Ok(Value::Dict(map)),
            Token::Open("key") => {
                let key = unescape(&leaf("key", tokens)?);
                let next = tokens.next().ok_or("dict key without value")?;
                map.insert(key, value(next, tokens)?);
            }
            Token::Empty("key") => {
                let next = tokens.next().ok_or("dict key without value")?;
                map.insert(String::new(), value(next, tokens)?);
            }
            _ => return Err("dict entries must start with <key>".into()),
        }
    }
}

fn array(tokens: &mut Tokens) -> Result<Value, String> {
    let mut items = Vec::new();
    loop {
        match tokens.next().ok_or("unterminated <array>")? {
            Token::Close("array") => return Ok(Value::Array(items)),
            other => items.push(value(other, tokens)?),
        }
    }
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_diskutil_shapes() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>AllDisks</key>
	<array><string>disk0</string><string>disk0s1</string></array>
	<key>Content</key>
	<string></string>
	<key>Name</key>
	<string>Tom &amp; Jerry &lt;x&gt;</string>
	<key>TotalSize</key>
	<integer>536870912</integer>
	<key>Writable</key>
	<true/>
	<key>Nested</key>
	<dict><key>Empty</key><array/></dict>
</dict>
</plist>"#;
        let root = parse(xml).unwrap();
        assert_eq!(root.items("AllDisks").len(), 2);
        assert_eq!(root.text("Content"), Some(""));
        assert_eq!(root.text("Name"), Some("Tom & Jerry <x>"));
        assert_eq!(root.integer("TotalSize"), Some(536870912));
        assert_eq!(root.flag("Writable"), Some(true));
        assert_eq!(root.get("Nested").unwrap().items("Empty").len(), 0);
    }
}
