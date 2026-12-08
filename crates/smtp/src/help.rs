use std::io::{self, Write};

const COMMANDS: &[(&str, &str)] = &[
    ("EHLO", "EHLO hostname"),
    ("HELO", "HELO hostname"),
    ("MAIL", "MAIL FROM:<reverse-path>"),
    ("RCPT", "RCPT TO:<forward-path>"),
    (
        "DATA",
        "DATA (end the message with a line containing one dot)",
    ),
    ("RSET", "RSET"),
    ("NOOP", "NOOP [string]"),
    ("VRFY", "VRFY string (address verification is unavailable)"),
    ("HELP", "HELP [command]"),
    ("QUIT", "QUIT"),
];

pub(super) fn reply(
    out: &mut impl Write,
    topic: &str,
    starttls: bool,
    auth: bool,
    extended: bool,
    submitter_parameter: bool,
) -> io::Result<()> {
    let commands = COMMANDS
        .iter()
        .copied()
        .chain(starttls.then_some(("STARTTLS", "STARTTLS")))
        .chain(auth.then_some(("AUTH", "AUTH PLAIN [initial-response]")));
    if topic.is_empty() {
        out.write_all(b"214 Commands:")?;
        for (name, _) in commands {
            write!(out, " {name}")?;
        }
        return out.write_all(b"\r\n");
    }
    for (name, syntax) in commands {
        if name.eq_ignore_ascii_case(topic) {
            let options = if name == "MAIL" && extended {
                if submitter_parameter {
                    " [SIZE=octets] [AUTH=submitter]"
                } else {
                    " [SIZE=octets]"
                }
            } else {
                ""
            };
            return write!(out, "214 {syntax}{options}\r\n");
        }
    }
    out.write_all(b"504 No help for this command\r\n")
}
