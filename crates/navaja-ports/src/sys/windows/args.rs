//! Splits a Windows command line into arguments. Windows keeps one string;
//! each program splits it itself, and nearly all follow the rules of the
//! Microsoft C runtime (and `CommandLineToArgvW`), which Rust's own
//! `std::env::args` follows too:
//!
//! - The program, the first argument, ends at the first space or tab outside
//!   quotes; a quote only toggles quoting there, with no escapes.
//! - After it, spaces and tabs outside quotes separate arguments.
//! - Backslashes followed by a quote are halved; an odd count escapes the
//!   quote. Backslashes not followed by a quote are literal.
//! - Inside quotes, `""` is one literal quote.
//!
//! A program that parses its command line otherwise (such as `cmd.exe`'s
//! `/c` string) still gets these arguments: that is the shape the list and
//! masking work with.

const QUOTE: char = '"';
const BACKSLASH: char = '\\';

fn is_blank(c: char) -> bool {
    c == ' ' || c == '\t'
}

/// The arguments of `line`, the program first. An empty line has none.
pub(super) fn split(line: &str) -> Vec<String> {
    let mut chars = line.chars().peekable();
    let mut out = Vec::new();
    if line.is_empty() {
        return out;
    }

    // The program.
    let mut cur = String::new();
    let mut quoted = false;
    for c in chars.by_ref() {
        match c {
            QUOTE => quoted = !quoted,
            c if is_blank(c) && !quoted => break,
            c => cur.push(c),
        }
    }
    out.push(cur);
    while chars.next_if(|&c| is_blank(c)).is_some() {}

    // The rest.
    let mut cur = String::new();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        match c {
            c if is_blank(c) && !quoted => {
                out.push(std::mem::take(&mut cur));
                while chars.next_if(|&c| is_blank(c)).is_some() {}
            }
            BACKSLASH => {
                let mut n = 1;
                while chars.next_if_eq(&BACKSLASH).is_some() {
                    n += 1;
                }
                if chars.peek() == Some(&QUOTE) {
                    cur.extend(std::iter::repeat_n(BACKSLASH, n / 2));
                    if n % 2 == 1 {
                        chars.next();
                        cur.push(QUOTE);
                    }
                } else {
                    cur.extend(std::iter::repeat_n(BACKSLASH, n));
                }
            }
            QUOTE if quoted => match chars.peek() {
                Some(&QUOTE) => {
                    cur.push(QUOTE);
                    chars.next();
                }
                Some(_) => quoted = false,
                // A quoted argument that runs to the end, even an empty one.
                None => break,
            },
            QUOTE => quoted = true,
            c => cur.push(c),
        }
    }
    if !cur.is_empty() || quoted {
        out.push(cur);
    }
    out
}
