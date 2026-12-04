//! Masks command-line arguments that look like secrets before an explanation
//! leaves the crate (docs/architecture.md §7, "From facts to text").
//!
//! The rule, applied to each argument in turn:
//!
//! 1. **Secret names.** A name is secret when, lowercased with `-`, `_` and
//!    `.` removed, it contains `password`, `passwd`, `passphrase`, `secret`,
//!    `token`, `apikey`, `accesskey`, `privatekey`, `credential` or
//!    `authorization`, or when one of its words is `pass`, `auth` or `key`.
//!    - `--name=value`, `NAME=value` and `Name: value` keep the name and mask
//!      the value.
//!    - A bare `--name` or `-name` masks the next argument, unless that one
//!      starts with `-` (so `mongod --auth --port 27017` keeps its port).
//! 2. **Bearer tokens.** `Bearer` masks the next argument, and an argument
//!    that starts with `Bearer ` keeps the word and masks the rest.
//! 3. **Passwords in URLs.** `scheme://user:password@host` keeps the user
//!    and masks the password, anywhere in an argument.
//! 4. **Token shapes.** A JWT (`eyJ` and three dot-separated parts),
//!    GitHub tokens (`ghp_`, `gho_`, `ghu_`, `ghs_`, `ghr_`, `github_pat_`),
//!    GitLab's `glpat-`, Slack's `xoxa-`, `xoxb-`, `xoxp-`, `xoxr-` and
//!    `xoxs-`, Stripe's `sk_live_`, `sk_test_`, `rk_live_` and `rk_test_`,
//!    `sk-` keys of 20 characters or more, and AWS access key IDs (`AKIA`
//!    or `ASIA` and 16 upper-case letters or digits) are masked whole, alone
//!    or as a value after `=`.
//! 5. **MySQL's glued password.** When the program is one of MySQL's or
//!    MariaDB's clients ([`MYSQL_CLIENTS`], by the first argument's file
//!    name), `-p<password>` keeps `-p` and masks the rest. A bare `-p`,
//!    which asks for the password, is left alone.
//!
//! A masked value reads [`MASK`]. Masking is one-way and errs towards
//! hiding: an ordinary argument that happens to follow `--key` is masked
//! too. Not covered: values glued to another program's short flag, which
//! can't be told apart from its other short flags.

/// What a masked value reads.
pub const MASK: &str = "***";

/// MySQL's and MariaDB's clients, whose `-p` takes the password glued to
/// it (`mysql -psecret`): lower case, without `.exe`.
pub const MYSQL_CLIENTS: &[&str] = &[
    "mariadb",
    "mariadb-admin",
    "mariadb-binlog",
    "mariadb-check",
    "mariadb-dump",
    "mariadb-import",
    "mariadb-show",
    "mariadb-slap",
    "mysql",
    "mysqladmin",
    "mysqlbinlog",
    "mysqlcheck",
    "mysqldump",
    "mysqlimport",
    "mysqlpump",
    "mysqlshow",
    "mysqlslap",
];

/// `args` with every secret-looking value replaced by [`MASK`].
pub fn args(args: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(args.len());
    let mut mask_next = false;
    let mysql = args.first().is_some_and(|program| is_mysql_client(program));
    for (i, arg) in args.iter().enumerate() {
        if mask_next {
            mask_next = false;
            if !arg.starts_with('-') {
                out.push(MASK.to_owned());
                continue;
            }
        }
        if mysql && i > 0 && arg.len() > 2 && arg.starts_with("-p") {
            out.push(format!("-p{MASK}"));
            continue;
        }
        let (masked, next) = one(arg);
        mask_next = next;
        out.push(masked);
    }
    out
}

/// One argument, masked, and whether the next one must be masked too.
fn one(arg: &str) -> (String, bool) {
    if arg.eq_ignore_ascii_case("bearer") {
        return (arg.to_owned(), true);
    }
    if arg.len() > 7 && arg.is_char_boundary(7) && arg[..7].eq_ignore_ascii_case("bearer ") {
        return (format!("{}{MASK}", &arg[..7]), false);
    }

    // `--name=value` and `NAME=value`.
    if let Some((name, value)) = arg.split_once('=')
        && !name.is_empty()
        && !name.contains(char::is_whitespace)
    {
        let bare = name.trim_start_matches('-');
        if is_secret_name(bare) {
            return (format!("{name}={MASK}"), false);
        }
        if is_token(value) {
            return (format!("{name}={MASK}"), false);
        }
    }

    // `Name: value`, as in `-H "Authorization: Bearer …"`.
    if let Some((name, _)) = arg.split_once(": ")
        && !name.is_empty()
        && !name.contains(char::is_whitespace)
        && is_secret_name(name)
    {
        return (format!("{name}: {MASK}"), false);
    }

    // A bare `--name`: the value is the next argument.
    if let Some(name) = arg.strip_prefix('-')
        && !arg.contains('=')
    {
        let name = name.trim_start_matches('-');
        if !name.is_empty() && is_secret_name(name) {
            return (arg.to_owned(), true);
        }
    }

    if is_token(arg) {
        return (MASK.to_owned(), false);
    }
    (mask_url_passwords(arg), false)
}

/// Whether `program`, a path or a name, is one of [`MYSQL_CLIENTS`].
fn is_mysql_client(program: &str) -> bool {
    let name = super::file_name(program).to_ascii_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    MYSQL_CLIENTS.contains(&name)
}

const SECRET_PARTS: [&str; 10] = [
    "password",
    "passwd",
    "passphrase",
    "secret",
    "token",
    "apikey",
    "accesskey",
    "privatekey",
    "credential",
    "authorization",
];

const SECRET_WORDS: [&str; 3] = ["pass", "auth", "key"];

/// Whether a flag, variable or header name names a secret.
fn is_secret_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let joined: String = lower
        .chars()
        .filter(|c| !matches!(c, '-' | '_' | '.'))
        .collect();
    SECRET_PARTS.iter().any(|part| joined.contains(part))
        || lower
            .split(['-', '_', '.'])
            .any(|word| SECRET_WORDS.contains(&word))
}

/// Whether a whole value has a well-known token's shape.
fn is_token(value: &str) -> bool {
    const PREFIXES: [&str; 16] = [
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "ghr_",
        "github_pat_",
        "glpat-",
        "xoxa-",
        "xoxb-",
        "xoxp-",
        "xoxr-",
        "xoxs-",
        "sk_live_",
        "sk_test_",
        "rk_live_",
        "rk_test_",
    ];
    let token_chars = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    };
    if PREFIXES.iter().any(|p| {
        value.len() > p.len() + 8 && value.starts_with(p) && token_chars(&value[p.len()..])
    }) {
        return true;
    }
    if value.len() >= 20
        && let Some(rest) = value.strip_prefix("sk-")
        && token_chars(rest)
    {
        return true;
    }
    if value.len() == 20
        && (value.starts_with("AKIA") || value.starts_with("ASIA"))
        && value[4..]
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
    {
        return true;
    }
    // A JWT: `eyJ` (a JSON object's start in base64url) and three parts.
    if value.starts_with("eyJ") {
        let parts: Vec<&str> = value.split('.').collect();
        if parts.len() == 3 && parts[..2].iter().all(|p| token_chars(p)) {
            return parts[2].is_empty() || token_chars(parts[2]);
        }
    }
    false
}

/// Masks the password in every `scheme://user:password@host` in `arg`.
fn mask_url_passwords(arg: &str) -> String {
    let mut out = String::with_capacity(arg.len());
    let mut rest = arg;
    while let Some(i) = rest.find("://") {
        let (before, after) = rest.split_at(i + 3);
        out.push_str(before);
        // The authority ends at the first `/`, `?`, `#` or whitespace.
        let end = after
            .find(|c: char| matches!(c, '/' | '?' | '#') || c.is_whitespace())
            .unwrap_or(after.len());
        let authority = &after[..end];
        match authority.rfind('@') {
            Some(at) => {
                let userinfo = &authority[..at];
                match userinfo.split_once(':') {
                    Some((user, password)) if !password.is_empty() => {
                        out.push_str(user);
                        out.push(':');
                        out.push_str(MASK);
                    }
                    _ => out.push_str(userinfo),
                }
                out.push_str(&authority[at..]);
            }
            None => out.push_str(authority),
        }
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}
