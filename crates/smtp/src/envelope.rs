//! MAIL extension parameters are validated separately from the reverse path.
#[derive(Clone, Copy)]
pub(super) struct Path<'a> {
    pub address: &'a [u8],
    pub suffix: &'a [u8],
    end: usize,
}

// Locate the original path without unescaping the quoted local part.
pub(super) fn path(command: &[u8]) -> Option<Path<'_>> {
    let colon = command.iter().position(|b| *b == b':')?;
    let start = colon
        + 1
        + command[colon + 1..]
            .iter()
            .position(|b| !b.is_ascii_whitespace())?;
    if command[start] != b'<' {
        return None;
    }
    let mut quoted = false;
    let mut bytes = command[start + 1..].iter().enumerate();
    while let Some((offset, &b)) = bytes.next() {
        match b {
            b'"' => quoted = !quoted,
            b'\\' if quoted => {
                bytes.next()?;
            }
            b'>' if !quoted => {
                let end = start + offset + 2;
                return Some(Path {
                    address: &command[start + 1..end - 1],
                    suffix: &command[end..],
                    end,
                });
            }
            _ => (),
        }
    }
    None
}

pub(super) struct MailOptions {
    pub end: usize,
    pub size: usize,
}

pub(super) fn mail_options(
    command: &[u8],
    path: Option<Path<'_>>,
    extended: bool,
    auth: bool,
) -> Result<Option<MailOptions>, &'static str> {
    const TOO_LONG: &str = "500 Command too long";
    const UNSUPPORTED: &str = "555 Unsupported MAIL parameter";
    let ordinary = (command.len() <= 512).then_some(None).ok_or(TOO_LONG);
    if command.len() > 1038 {
        return Err(TOO_LONG);
    }
    if !command
        .get(..5)
        .is_some_and(|v| v.eq_ignore_ascii_case(b"MAIL "))
    {
        return ordinary;
    }
    let Some(path) = path else {
        return ordinary;
    };
    let suffix = path.suffix.strip_suffix(b"\r\n").unwrap_or_default();
    if suffix.trim_ascii().is_empty() {
        return ordinary;
    }
    if !extended || !suffix.starts_with(b" ") {
        return if command.len() > 512 {
            Err(TOO_LONG)
        } else {
            Err(UNSUPPORTED)
        };
    }
    let mut size = None;
    let mut submitter = false;
    for field in suffix.split(|&b| b == b' ').filter(|s| !s.is_empty()) {
        let Some(prefix) = field.get(..5) else {
            return Err(UNSUPPORTED);
        };
        let value = &field[5..];
        if prefix.eq_ignore_ascii_case(b"SIZE=") && size.is_none() {
            if !(1..=20).contains(&value.len()) || !value.iter().all(u8::is_ascii_digit) {
                return Err("501 Invalid SIZE parameter");
            }
            size = Some(value.iter().fold(0usize, |n, digit| {
                n.saturating_mul(10)
                    .saturating_add(usize::from(digit - b'0'))
            }));
        } else if prefix.eq_ignore_ascii_case(b"AUTH=") && auth && !submitter {
            if !valid_submitter(value) {
                return Err("501 Invalid AUTH parameter");
            }
            submitter = true;
        } else {
            return Err(UNSUPPORTED);
        }
    }
    let limit = 512 + if size.is_some() { 26 } else { 0 } + if submitter { 500 } else { 0 };
    if command.len() > limit {
        return Err(TOO_LONG);
    }
    Ok(Some(MailOptions {
        end: path.end,
        size: size.unwrap_or(0),
    }))
}

// Accept RFC 4954 xtext without trusting it as an authenticated sender identity.
fn valid_submitter(value: &[u8]) -> bool {
    if value == b"<>" {
        return true;
    }
    let mut decoded = Vec::new();
    let mut chars = value.iter().copied();
    while let Some(byte) = chars.next() {
        match byte {
            b'+' => {
                let hex = |c: u8| match c {
                    b'0'..=b'9' => Some(c - b'0'),
                    b'A'..=b'F' => Some(c - b'A' + 10),
                    _ => None,
                };
                let (Some(a), Some(b)) = (chars.next().and_then(hex), chars.next().and_then(hex))
                else {
                    return false;
                };
                decoded.push(a * 16 + b);
            }
            b'!'..=b'~' if byte != b'=' => decoded.push(byte),
            _ => return false,
        }
    }
    std::str::from_utf8(&decoded)
        .is_ok_and(|address| rmail_core::normalize_recipient(address).is_ok())
}

#[cfg(test)]
mod tests {
    fn mail_options(
        command: &[u8],
        extended: bool,
        auth: bool,
    ) -> Result<Option<super::MailOptions>, &'static str> {
        super::mail_options(command, super::path(command), extended, auth)
    }

    #[test]
    fn submission_line_budget_depends_on_the_parameters_present() {
        for (parameters, limit) in [
            ("AUTH=<>", 1012),
            ("SIZE=50", 538),
            ("AUTH=<> SIZE=50", 1038),
            ("SIZE=50 AUTH=<>", 1038),
        ] {
            let command = |length: usize| {
                let padding = length - "MAIL FROM:<>".len() - parameters.len() - 2;
                format!("MAIL FROM:<>{}{parameters}\r\n", " ".repeat(padding))
            };
            assert!(mail_options(command(limit).as_bytes(), true, true).is_ok());
            assert_eq!(
                mail_options(command(limit + 1).as_bytes(), true, true).err(),
                Some("500 Command too long")
            );
        }
    }
}
