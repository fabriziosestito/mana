use std::fmt;

#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Module,
    Attributes,
    Fun,
    Let,
    Letrec,
    In,
    Case,
    Of,
    When,
    End,
    Call,
    Apply,
    Primop,
    Do,
    Try,
    Catch,
    Receive,
    After,
    Int(i64),
    BigInt(String),
    Float(f64),
    Atom(String),
    Var(String),
    Str(String),
    Char(i64),
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    BinOpen,
    BinClose,
    SegOpen,
    MapOpen,
    MapClose,
    Assoc,
    ExactAssoc,
    Lt,
    Gt,
    Comma,
    Eq,
    Bar,
    Slash,
    Colon,
    Arrow,
    AnnoBar,
    Eof,
}

impl fmt::Display for Tok {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self)
    }
}

pub struct Lexer<'a> {
    src: &'a [u8],
    pos: usize,
    pub line: usize,
}

pub type LexResult<T> = Result<T, String>;

impl<'a> Lexer<'a> {
    pub fn new(src: &'a str) -> Self {
        Lexer {
            src: src.as_bytes(),
            pos: 0,
            line: 1,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.src.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<u8> {
        let c = self.peek();
        if c == Some(b'\n') {
            self.line += 1;
        }
        if c.is_some() {
            self.pos += 1;
        }
        c
    }

    /// The character that starts with the byte `first`, which `bump` returned.
    fn rest_of_char(&mut self, first: u8) -> char {
        if first.is_ascii() {
            return first as char;
        }
        // The source is a `str`, so a non-ASCII byte starts a whole character.
        let bytes = &self.src[self.pos - 1..];
        let len = first.leading_ones() as usize;
        let c = std::str::from_utf8(&bytes[..len])
            .ok()
            .and_then(|s| s.chars().next())
            .expect("a str holds whole characters");
        self.pos += len - 1;
        c
    }

    fn skip_trivia(&mut self) {
        loop {
            match self.peek() {
                Some(c) if c.is_ascii_whitespace() => {
                    self.bump();
                }
                Some(b'%') => {
                    while let Some(c) = self.peek() {
                        if c == b'\n' {
                            break;
                        }
                        self.bump();
                    }
                }
                _ => break,
            }
        }
    }

    pub fn next_token(&mut self) -> LexResult<Tok> {
        self.skip_trivia();
        let c = match self.bump() {
            None => return Ok(Tok::Eof),
            Some(c) => c,
        };
        match c {
            b'(' => Ok(Tok::LParen),
            b')' => Ok(Tok::RParen),
            b'{' => Ok(Tok::LBrace),
            // `}#` closes a bitstring and `}~` closes a map. In valid Core
            // Erlang, `#` or `~` never comes directly after a tuple-close `}`.
            b'}' => match self.peek() {
                Some(b'#') => {
                    self.bump();
                    Ok(Tok::BinClose)
                }
                Some(b'~') => {
                    self.bump();
                    Ok(Tok::MapClose)
                }
                _ => Ok(Tok::RBrace),
            },
            b'~' => match self.bump() {
                Some(b'{') => Ok(Tok::MapOpen),
                other => Err(format!("line {}: unexpected '~{:?}'", self.line, other)),
            },
            b'#' => match self.bump() {
                Some(b'{') => Ok(Tok::BinOpen),
                Some(b'<') => Ok(Tok::SegOpen),
                other => Err(format!("line {}: unexpected '#{:?}'", self.line, other)),
            },
            b'[' => Ok(Tok::LBracket),
            b']' => Ok(Tok::RBracket),
            b'<' => Ok(Tok::Lt),
            b'>' => Ok(Tok::Gt),
            b',' => Ok(Tok::Comma),
            b'=' => {
                if self.peek() == Some(b'>') {
                    self.bump();
                    Ok(Tok::Assoc)
                } else {
                    Ok(Tok::Eq)
                }
            }
            b'|' => Ok(Tok::Bar),
            b'/' => Ok(Tok::Slash),
            b':' => {
                if self.peek() == Some(b'=') {
                    self.bump();
                    Ok(Tok::ExactAssoc)
                } else {
                    Ok(Tok::Colon)
                }
            }
            b'-' => match self.peek() {
                Some(b'>') => {
                    self.bump();
                    Ok(Tok::Arrow)
                }
                Some(b'|') => {
                    self.bump();
                    Ok(Tok::AnnoBar)
                }
                Some(d) if d.is_ascii_digit() => self.lex_number(true),
                other => Err(format!("line {}: unexpected '-{:?}'", self.line, other)),
            },
            b'\'' => self.lex_quoted_atom(),
            b'"' => self.lex_string(),
            b'$' => self.lex_char(),
            d if d.is_ascii_digit() => {
                self.pos -= 1;
                self.lex_number(false)
            }
            a if a.is_ascii_lowercase() => {
                self.pos -= 1;
                let word = self.lex_name();
                Ok(match word.as_str() {
                    "module" => Tok::Module,
                    "attributes" => Tok::Attributes,
                    "fun" => Tok::Fun,
                    "let" => Tok::Let,
                    "letrec" => Tok::Letrec,
                    "in" => Tok::In,
                    "case" => Tok::Case,
                    "of" => Tok::Of,
                    "when" => Tok::When,
                    "end" => Tok::End,
                    "call" => Tok::Call,
                    "apply" => Tok::Apply,
                    "primop" => Tok::Primop,
                    "do" => Tok::Do,
                    "try" => Tok::Try,
                    "catch" => Tok::Catch,
                    "receive" => Tok::Receive,
                    "after" => Tok::After,
                    _ => Tok::Atom(word),
                })
            }
            v if v.is_ascii_uppercase() || v == b'_' => {
                self.pos -= 1;
                Ok(Tok::Var(self.lex_name()))
            }
            other => match self.rest_of_char(other) {
                c if c.is_alphabetic() => Ok(Tok::Var(format!("{c}{}", self.lex_name()))),
                c => Err(format!("line {}: unexpected character '{c}'", self.line)),
            },
        }
    }

    fn lex_name(&mut self) -> String {
        let start = self.pos;
        // Variable names that Elixir generates contain '?', '!', and any
        // character that an identifier can have. No other token starts with
        // a character outside ASCII.
        while self.peek().is_some_and(|c| {
            !c.is_ascii() || c.is_ascii_alphanumeric() || matches!(c, b'_' | b'@' | b'?' | b'!')
        }) {
            self.bump();
        }
        String::from_utf8_lossy(&self.src[start..self.pos]).into_owned()
    }

    fn lex_number(&mut self, negative: bool) -> LexResult<Tok> {
        let start = self.pos;
        while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
            self.bump();
        }
        let is_float = self.peek() == Some(b'.')
            && matches!(self.src.get(self.pos + 1), Some(c) if c.is_ascii_digit());
        if is_float {
            self.bump();
            while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                self.bump();
            }
            if matches!(self.peek(), Some(b'e' | b'E')) {
                self.bump();
                if matches!(self.peek(), Some(b'+' | b'-')) {
                    self.bump();
                }
                while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                    self.bump();
                }
            }
            let text = String::from_utf8_lossy(&self.src[start..self.pos]);
            let v: f64 = text
                .parse()
                .map_err(|e| format!("line {}: bad float '{}': {}", self.line, text, e))?;
            return Ok(Tok::Float(if negative { -v } else { v }));
        }
        let text = String::from_utf8_lossy(&self.src[start..self.pos]);
        const SMALL_MAX: i64 = (1 << 60) - 1;
        const SMALL_MIN: i64 = -(1 << 60);
        match text.parse::<i64>() {
            Ok(v) => {
                let v = if negative { -v } else { v };
                if (SMALL_MIN..=SMALL_MAX).contains(&v) {
                    Ok(Tok::Int(v))
                } else {
                    Ok(Tok::BigInt(if negative {
                        format!("-{}", text)
                    } else {
                        text.into_owned()
                    }))
                }
            }
            Err(_) => Ok(Tok::BigInt(if negative {
                format!("-{}", text)
            } else {
                text.into_owned()
            })),
        }
    }

    fn lex_quoted_atom(&mut self) -> LexResult<Tok> {
        let mut s = String::new();
        loop {
            match self.bump() {
                None => return Err(format!("line {}: unterminated atom", self.line)),
                Some(b'\'') => break,
                Some(b'\\') => s.push(self.lex_escape()?),
                Some(c) => s.push(self.rest_of_char(c)),
            }
        }
        Ok(Tok::Atom(s))
    }

    fn lex_string(&mut self) -> LexResult<Tok> {
        let mut s = String::new();
        loop {
            match self.bump() {
                None => return Err(format!("line {}: unterminated string", self.line)),
                Some(b'"') => break,
                Some(b'\\') => s.push(self.lex_escape()?),
                Some(c) => s.push(self.rest_of_char(c)),
            }
        }
        Ok(Tok::Str(s))
    }

    fn lex_char(&mut self) -> LexResult<Tok> {
        match self.bump() {
            None => Err(format!("line {}: unterminated char", self.line)),
            Some(b'\\') => Ok(Tok::Char(self.lex_escape()? as i64)),
            Some(c) => Ok(Tok::Char(self.rest_of_char(c) as i64)),
        }
    }

    fn lex_escape(&mut self) -> LexResult<char> {
        let c = self
            .bump()
            .ok_or_else(|| format!("line {}: unterminated escape", self.line))?;
        Ok(match c {
            b'n' => '\n',
            b'r' => '\r',
            b't' => '\t',
            b'b' => '\u{8}',
            b'f' => '\u{c}',
            b'v' => '\u{b}',
            b'e' => '\u{1b}',
            b's' => ' ',
            b'd' => '\u{7f}',
            b'0'..=b'7' => {
                let mut code = (c - b'0') as u32;
                for _ in 0..2 {
                    match self.peek() {
                        Some(d @ b'0'..=b'7') => code = code * 8 + (d - b'0') as u32,
                        _ => break,
                    }
                    self.bump();
                }
                self.escaped_char(code)?
            }
            b'x' => {
                let mut code = 0u32;
                if self.peek() == Some(b'{') {
                    self.bump();
                    loop {
                        match self.bump() {
                            Some(b'}') => break,
                            Some(d) if d.is_ascii_hexdigit() => {
                                code = code.saturating_mul(16) + (d as char).to_digit(16).unwrap()
                            }
                            _ => return Err(format!("line {}: bad \\x escape", self.line)),
                        }
                    }
                } else {
                    for _ in 0..2 {
                        match self.bump().and_then(|d| (d as char).to_digit(16)) {
                            Some(d) => code = code * 16 + d,
                            None => return Err(format!("line {}: bad \\x escape", self.line)),
                        }
                    }
                }
                self.escaped_char(code)?
            }
            b'^' => match self.bump() {
                Some(c) => (c & 0x1f) as char,
                None => return Err(format!("line {}: unterminated escape", self.line)),
            },
            other => self.rest_of_char(other),
        })
    }

    fn escaped_char(&self, code: u32) -> LexResult<char> {
        char::from_u32(code)
            .ok_or_else(|| format!("line {}: {:#x} is not a character", self.line, code))
    }
}

pub fn tokenize(src: &str) -> LexResult<Vec<(Tok, usize)>> {
    let mut lx = Lexer::new(src);
    let mut out = Vec::new();
    loop {
        let line = lx.line;
        let t = lx.next_token()?;
        let done = t == Tok::Eof;
        out.push((t, line));
        if done {
            return Ok(out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lexes_variables_outside_ascii() {
        let toks: Vec<Tok> = tokenize("_Élan Äß_é1 Ünused _日本@1")
            .unwrap()
            .into_iter()
            .map(|t| t.0)
            .collect();
        let var = |v: &str| Tok::Var(v.into());
        assert_eq!(
            toks,
            [
                var("_Élan"),
                var("Äß_é1"),
                var("Ünused"),
                var("_日本@1"),
                Tok::Eof
            ]
        );
        assert!(tokenize("×").is_err());
    }
}
