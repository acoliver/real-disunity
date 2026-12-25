use super::{Scalar, ScalarStyle, YamlError};

/// Whether `text`, starting with a quote, contains that quote's closing quote.
pub(crate) fn quoted_complete(text: &str) -> bool {
    closing(text).is_some()
}

/// A complete quoted scalar with nothing but whitespace after the closing quote.
pub(crate) fn quoted(text: &str, line: usize) -> Result<Scalar, YamlError> {
    let (scalar, end) = read_quoted(text, line)?;
    if !text[end..].trim().is_empty() {
        return Err(YamlError::syntax(line, "content after a quoted scalar"));
    }
    Ok(scalar)
}

/// Decodes the quoted scalar at the start of `text` and returns the byte offset after it.
pub(crate) fn read_quoted(text: &str, line: usize) -> Result<(Scalar, usize), YamlError> {
    let close = closing(text).ok_or_else(|| YamlError::syntax(line, "unterminated quote"))?;
    let body = &text[1..close];
    let scalar = if text.starts_with('\'') {
        Scalar::new(
            fold(body, false).replace("''", "'"),
            ScalarStyle::SingleQuoted,
        )
    } else {
        Scalar::new(
            unescape(&fold(body, true), line)?,
            ScalarStyle::DoubleQuoted,
        )
    };
    Ok((scalar, close + 1))
}

/// Byte offset of the quote closing the quoted scalar at the start of `text`.
fn closing(text: &str) -> Option<usize> {
    let quote = text.chars().next()?;
    let mut chars = text.char_indices().skip(1).peekable();
    while let Some((index, c)) = chars.next() {
        match (quote, c) {
            ('\'', '\'') if chars.peek().is_some_and(|(_, next)| *next == '\'') => {
                chars.next();
            }
            ('"', '\\') => {
                chars.next();
            }
            (q, c) if q == c => return Some(index),
            _ => {}
        }
    }
    None
}

/// YAML line folding: a single line break becomes a space and each empty line a newline.
/// In double-quoted scalars a line ending in an escaping backslash joins without a space.
fn fold(body: &str, escapes: bool) -> String {
    let Some((first, rest)) = body.split_once('\n') else {
        return body.to_owned();
    };
    let (middle, last) = match rest.rsplit_once('\n') {
        Some((middle, last)) => (Some(middle), last),
        None => (None, rest),
    };
    let mut text = String::new();
    let mut join = push_line(&mut text, first.trim_end(), escapes);
    let mut blanks = 0;
    for line in middle.into_iter().flat_map(|lines| lines.split('\n')) {
        let part = line.trim();
        if part.is_empty() {
            blanks += 1;
            continue;
        }
        push_break(&mut text, blanks, join);
        blanks = 0;
        join = push_line(&mut text, part, escapes);
    }
    push_break(&mut text, blanks, join);
    text.push_str(last.trim_start());
    text
}

/// Appends a line that another line follows. Returns whether its escaped line break joins the
/// two without a space.
fn push_line(text: &mut String, part: &str, escapes: bool) -> bool {
    let joined = part
        .strip_suffix('\\')
        .filter(|_| escapes && ends_with_escape(part));
    text.push_str(joined.unwrap_or(part));
    joined.is_some()
}

/// Appends what the line break after `blanks` empty lines folds to.
fn push_break(text: &mut String, blanks: usize, join: bool) {
    match (join, blanks) {
        (true, _) => {}
        (false, 0) => text.push(' '),
        (false, _) => text.extend(std::iter::repeat_n('\n', blanks)),
    }
}

fn ends_with_escape(part: &str) -> bool {
    part.bytes().rev().take_while(|b| *b == b'\\').count() % 2 == 1
}

fn unescape(text: &str, line: usize) -> Result<String, YamlError> {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let escape = chars
            .next()
            .ok_or_else(|| YamlError::syntax(line, "dangling escape"))?;
        out.push(match escape {
            'x' => hex(&mut chars, 2, line)?,
            'u' => hex(&mut chars, 4, line)?,
            'U' => hex(&mut chars, 8, line)?,
            other => one_character_escape(other)
                .ok_or_else(|| YamlError::syntax(line, format!("unknown escape `\\{other}`")))?,
        });
    }
    Ok(out)
}

fn one_character_escape(escape: char) -> Option<char> {
    Some(match escape {
        '0' => '\0',
        'a' => '\u{7}',
        'b' => '\u{8}',
        't' | '\t' => '\t',
        'n' => '\n',
        'v' => '\u{b}',
        'f' => '\u{c}',
        'r' => '\r',
        'e' => '\u{1b}',
        ' ' => ' ',
        '\"' => '\"',
        '/' => '/',
        '\\' => '\\',
        'N' => '\u{85}',
        '_' => '\u{a0}',
        'L' => '\u{2028}',
        'P' => '\u{2029}',
        _ => return None,
    })
}

fn hex(chars: &mut std::str::Chars<'_>, digits: usize, line: usize) -> Result<char, YamlError> {
    let code: String = chars.by_ref().take(digits).collect();
    if code.len() != digits {
        return Err(YamlError::syntax(line, "short hexadecimal escape"));
    }
    u32::from_str_radix(&code, 16)
        .ok()
        .and_then(char::from_u32)
        .ok_or_else(|| YamlError::syntax(line, format!("invalid escape code `{code}`")))
}

#[cfg(test)]
mod tests {
    use super::fold;

    #[test]
    fn line_breaks_fold_to_spaces_and_empty_lines_to_newlines() {
        for (body, expected) in [
            ("one", "one"),
            (" one ", " one "),
            ("one  \n  two", "one two"),
            ("one\n\n \n two ", "one\n\ntwo "),
            ("\none", " one"),
            ("one\n", "one "),
        ] {
            assert_eq!(fold(body, false), expected, "{body:?}");
            assert_eq!(fold(body, true), expected, "{body:?}");
        }
    }

    #[test]
    fn only_an_escaping_backslash_joins_lines_without_a_space() {
        assert_eq!(fold("one\\\n  two", true), "onetwo");
        assert_eq!(fold("one\\\n\n  two", true), "onetwo");
        assert_eq!(fold("one\\\n  two", false), "one\\ two");
        assert_eq!(fold("one\\\\\n  two", true), "one\\\\ two");
    }
}
