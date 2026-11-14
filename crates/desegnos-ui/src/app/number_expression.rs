//! React's `numberExpression.ts`: arithmetic in compact number fields.
//!
//! Typing accepts arithmetic (`120*2`, `(10+5)*2`, `100/3`) and relative entries
//! (`+16`, `*2`, `/2`; subtraction is `+-8` because a leading `-` is an absolute number).
//! Units typed by habit (`24px`, `50%`) are ignored and results round to two decimals.
//! Anything else resolves to `None` and the field keeps its previous value.

/// The CSS units a stray suffix may name, longest alternatives first as in React.
const UNITS: [&str; 21] = [
    "vmin", "vmax", "rem", "deg", "rad", "turn", "px", "pt", "pc", "cm", "mm", "in", "ch", "ex",
    "fr", "ms", "em", "s", "vh", "vw", "%",
];

/// Turn a field draft into the text to commit, or `None` when it is not arithmetic.
/// An empty draft resolves to the empty string so optional fields can be cleared.
pub(super) fn resolve(input: &str, current: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Some(String::new());
    }
    let previous = current.trim();
    let base = if previous.is_empty() {
        None
    } else {
        previous
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
    };
    evaluate(trimmed, base).map(|value| value.to_string())
}

struct Cursor<'a> {
    text: &'a str,
    index: usize,
}

impl Cursor<'_> {
    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.index).copied()
    }
}

fn skip_space(cursor: &mut Cursor<'_>) {
    while cursor.peek().is_some_and(|byte| byte.is_ascii_whitespace()) {
        cursor.index += 1;
    }
}

/// `24px` -> `24`, `24px + 8px` -> `24 + 8`; only strips a unit directly after a number.
fn strip_units(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if let Some((end, _)) = read_number(input, i) {
            let mut unit_start = end;
            while unit_start < bytes.len() && bytes[unit_start].is_ascii_whitespace() {
                unit_start += 1;
            }
            if let Some(unit) = unit_len(&bytes[unit_start..]) {
                let after = unit_start + unit;
                let mut next = after;
                while next < bytes.len() && bytes[next].is_ascii_whitespace() {
                    next += 1;
                }
                if next == bytes.len() || matches!(bytes[next], b'-' | b'+' | b'*' | b'/' | b')') {
                    out.push_str(&input[i..end]);
                    i = after;
                    continue;
                }
            }
        }
        if let Some(ch) = input[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

fn unit_len(rest: &[u8]) -> Option<usize> {
    UNITS.iter().find_map(|unit| {
        let unit = unit.as_bytes();
        rest.get(..unit.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(unit))
            .then_some(unit.len())
    })
}

/// `[0-9]+(\.[0-9]*)?` or `\.[0-9]+`, as React's number pattern reads it.
fn read_number(text: &str, start: usize) -> Option<(usize, f64)> {
    let bytes = text.as_bytes();
    let mut i = start;
    let mut digits = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
        digits += 1;
    }
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
            digits += 1;
        }
    }
    if digits == 0 {
        return None;
    }
    text[start..i].parse::<f64>().ok().map(|value| (i, value))
}

fn evaluate(input: &str, current: Option<f64>) -> Option<f64> {
    let text = strip_units(input.trim());
    if text.is_empty() {
        return None;
    }
    let base = current.filter(|value| value.is_finite());
    let first = *text.as_bytes().first()?;
    let relative = match (base, first) {
        (Some(_), b'+' | b'*' | b'/') => Some(first),
        (None, b'*' | b'/') => return None,
        _ => None,
    };
    let text = match relative {
        Some(_) => &text[1..],
        None => text.as_str(),
    };
    if text.trim().is_empty() {
        return None;
    }
    let mut cursor = Cursor { text, index: 0 };
    let parsed = read_expression(&mut cursor)?;
    skip_space(&mut cursor);
    if cursor.index != text.len() || !parsed.is_finite() {
        return None;
    }
    let result = match relative {
        Some(b'+') => base? + parsed,
        Some(b'*') => base? * parsed,
        Some(_) => {
            if parsed == 0. {
                return None;
            }
            base? / parsed
        }
        None => parsed,
    };
    if !result.is_finite() {
        return None;
    }
    Some(round_number(result))
}

fn read_expression(cursor: &mut Cursor<'_>) -> Option<f64> {
    let mut left = read_term(cursor)?;
    loop {
        skip_space(cursor);
        let Some(operator) = cursor.peek() else {
            return Some(left);
        };
        if operator != b'+' && operator != b'-' {
            return Some(left);
        }
        cursor.index += 1;
        let right = read_term(cursor)?;
        left = if operator == b'+' {
            left + right
        } else {
            left - right
        };
    }
}

fn read_term(cursor: &mut Cursor<'_>) -> Option<f64> {
    let mut left = read_unary(cursor)?;
    loop {
        skip_space(cursor);
        let Some(operator) = cursor.peek() else {
            return Some(left);
        };
        if operator != b'*' && operator != b'/' {
            return Some(left);
        }
        cursor.index += 1;
        let right = read_unary(cursor)?;
        if operator == b'/' && right == 0. {
            return None;
        }
        left = if operator == b'*' {
            left * right
        } else {
            left / right
        };
    }
}

fn read_unary(cursor: &mut Cursor<'_>) -> Option<f64> {
    skip_space(cursor);
    match cursor.peek() {
        Some(sign @ (b'+' | b'-')) => {
            cursor.index += 1;
            let value = read_unary(cursor)?;
            Some(if sign == b'-' { -value } else { value })
        }
        _ => read_primary(cursor),
    }
}

fn read_primary(cursor: &mut Cursor<'_>) -> Option<f64> {
    skip_space(cursor);
    if cursor.peek() == Some(b'(') {
        cursor.index += 1;
        let value = read_expression(cursor)?;
        skip_space(cursor);
        if cursor.peek() != Some(b')') {
            return None;
        }
        cursor.index += 1;
        return Some(value);
    }
    let (end, value) = read_number(cursor.text, cursor.index)?;
    cursor.index = end;
    Some(value)
}

/// Round to at most two decimals as `Math.round` does, and normalise negative zero.
fn round_number(value: f64) -> f64 {
    let rounded = (value * 100. + 0.5).floor() / 100.;
    if rounded == 0. { 0. } else { rounded }
}
