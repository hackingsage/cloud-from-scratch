//! Redis's language. A request is a list of byte strings: `*2\r\n$3\r\nGET\r\n$1\r\na\r\n` is `GET a`.

pub const MAX_PARTS: usize = 1024;
/// The longest value, and some space for everything else
pub const MAX_REQUEST: usize = 17 << 20;

pub type Request = Vec<Vec<u8>>;

/// The client speaks another language. There's no way to go on after that.
#[derive(Debug, PartialEq, Eq)]
pub struct Wrong(pub &'static str);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// A short text without line breaks, such as `OK`
    Simple(&'static str),
    Error(String),
    Number(i64),
    Bytes(Vec<u8>),
    Nothing,
    List(Vec<Answer>),
}

// ANCHOR: parse
/// The first request, and how many bytes it has. `None`: it isn't complete yet. Nothing is taken from memory for what's only
/// announced.
pub fn parse(bytes: &[u8]) -> Result<Option<(Request, usize)>, Wrong> {
    let mut at = 0;
    let Some(count) = number(bytes, &mut at, b'*', MAX_PARTS)? else { return Ok(None) };
    let mut parts = Vec::new();
    for _ in 0..count {
        let Some(length) = number(bytes, &mut at, b'$', MAX_REQUEST)? else { return Ok(None) };
        let Some(part) = bytes[at..].get(..length + 2) else { return too_long(at + length) };
        if !part.ends_with(b"\r\n") {
            return Err(Wrong("a part isn't as long as announced"));
        }
        parts.push(at..at + length);
        at += length + 2;
    }
    let request = parts.into_iter().map(|part| bytes[part].to_vec()).collect();
    if at > MAX_REQUEST { too_long(at) } else { Ok(Some((request, at))) }
}
// ANCHOR_END: parse

fn too_long<T>(length: usize) -> Result<Option<T>, Wrong> {
    if length > MAX_REQUEST { Err(Wrong("the request is too long")) } else { Ok(None) }
}

/// A line like `$5\r\n`
fn number(bytes: &[u8], at: &mut usize, kind: u8, most: usize) -> Result<Option<usize>, Wrong> {
    let rest = &bytes[*at..];
    match rest.first() {
        None => return Ok(None),
        Some(first) if *first != kind => return Err(Wrong("this isn't Redis's language")),
        Some(_) => {}
    }
    // No number has more than 20 digits.
    let Some(end) = rest.iter().take(24).position(|b| *b == b'\r') else {
        return if rest.len() < 24 { Ok(None) } else { Err(Wrong("this isn't a number")) };
    };
    if rest.len() < end + 2 {
        return Ok(None);
    }
    let text = std::str::from_utf8(&rest[1..end]).ok().filter(|t| t.bytes().all(|b| b.is_ascii_digit()));
    let number = text.and_then(|t| t.parse().ok()).filter(|_| rest[end + 1] == b'\n');
    *at += end + 2;
    match number {
        Some(number) if number <= most => Ok(Some(number)),
        Some(_) => Err(Wrong("that's too much")),
        None => Err(Wrong("this isn't a number")),
    }
}

impl Answer {
    pub fn write(&self, out: &mut Vec<u8>) {
        match self {
            Answer::Simple(text) => out.extend(format!("+{text}\r\n").as_bytes()),
            // Whatever is in there, it must stay one line.
            Answer::Error(text) => out.extend(format!("-{}\r\n", text.replace(['\r', '\n'], " ")).as_bytes()),
            Answer::Number(n) => out.extend(format!(":{n}\r\n").as_bytes()),
            Answer::Nothing => out.extend(b"$-1\r\n"),
            Answer::Bytes(bytes) => {
                out.extend(format!("${}\r\n", bytes.len()).as_bytes());
                out.extend(bytes);
                out.extend(b"\r\n");
            }
            Answer::List(answers) => {
                out.extend(format!("*{}\r\n", answers.len()).as_bytes());
                answers.iter().for_each(|a| a.write(out));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GET: &[u8] = b"*2\r\n$3\r\nGET\r\n$1\r\na\r\n";

    #[test]
    fn cut_off_at_every_length() {
        let request = vec![b"GET".to_vec(), b"a".to_vec()];
        for length in 0..GET.len() {
            assert_eq!(parse(&GET[..length]), Ok(None), "{length}");
        }
        assert_eq!(parse(GET), Ok(Some((request.clone(), GET.len()))));
        assert_eq!(parse(&[GET, b"*1"].concat()), Ok(Some((request, GET.len()))));
    }

    #[test]
    fn wrong_ones() {
        let wrong: [&[u8]; 12] = [
            b"GET a\r\n",
            b"*-1\r\n",
            b"*1x\r\n",
            b"*\r\n",
            b"*+1\r\n",
            b"*1\rx",
            b"*1025\r\n",
            b"*1\r\n:3\r\n",
            b"*1\r\n$1\r\nabc",
            b"*1\r\n$1099511627776\r\n",
            b"*99999999999999999999999999",
            b"*1\r\n$18446744073709551615\r\n",
        ];
        for bytes in wrong {
            assert!(parse(bytes).is_err(), "{}", String::from_utf8_lossy(bytes));
        }
    }

    #[test]
    fn answers() {
        let all = Answer::List(vec![
            Answer::Simple("OK"),
            Answer::Error("ERR a\r\nb".into()),
            Answer::Number(-5),
            Answer::Bytes(b"x\r\n".to_vec()),
            Answer::Nothing,
        ]);
        let mut out = Vec::new();
        all.write(&mut out);
        assert_eq!(out, b"*5\r\n+OK\r\n-ERR a  b\r\n:-5\r\n$3\r\nx\r\n\r\n$-1\r\n");
    }
}
