//! Markdown composition shared by authenticated preview and MIME delivery.
mod links;
pub use links::{has_impersonating_link, mismatched_link_hosts};

use ammonia::{Builder, UrlRelative};
use mail_builder::MessageBuilder;
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd, html};
use std::io;

/// Retain document structure from received mail without resource URLs or active controls.
pub fn sanitize_received_html(source: &str) -> String {
    received_html(source, false).0
}

fn image_url(value: &str) -> Option<ammonia::Url> {
    let url = ammonia::Url::parse(value).ok()?;
    (url.scheme() == "https"
        && url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(url)
}

/// Returns sanitized markup and whether the message includes an eligible HTTPS image.
pub fn received_html(source: &str, show_images: bool) -> (String, bool) {
    use std::{
        borrow::Cow,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
    };
    let has_images = Arc::new(AtomicBool::default());
    let found = has_images.clone();
    let html = Builder::default()
        .tags(
            [
                "img",
                "p",
                "div",
                "span",
                "br",
                "hr",
                "h1",
                "h2",
                "h3",
                "h4",
                "h5",
                "h6",
                "strong",
                "b",
                "em",
                "i",
                "u",
                "s",
                "strike",
                "del",
                "blockquote",
                "pre",
                "code",
                "ul",
                "ol",
                "li",
                "table",
                "caption",
                "thead",
                "tbody",
                "tfoot",
                "tr",
                "th",
                "td",
                "sup",
                "sub",
            ]
            .into_iter()
            .collect(),
        )
        .tag_attributes(
            [("img", ["alt", "src"].into_iter().collect())]
                .into_iter()
                .collect(),
        )
        .url_relative(UrlRelative::Deny)
        .url_schemes(["https"].into_iter().collect())
        .attribute_filter(move |tag, name, value| {
            if name == "align" && !matches!(value, "left" | "center" | "right") {
                return None;
            }
            if tag == "img" && name == "src" {
                let url = image_url(value)?;
                found.store(true, Ordering::Relaxed);
                return show_images.then(|| Cow::Owned(url.to_string()));
            }
            Some(Cow::Borrowed(value))
        })
        .generic_attributes(["align"].into_iter().collect())
        .link_rel(None)
        .clean(source)
        .to_string();
    (html, has_images.load(Ordering::Relaxed))
}

pub struct Rendered {
    pub html: String,
    pub text: String,
}

pub fn render(source: &str) -> Rendered {
    render_markdown(source, false)
}

fn flush_quote_lines(output: &mut String, pending: &mut String, depth: usize) {
    if depth == 0 {
        output.push_str(pending);
    } else {
        // Bound plain-text expansion for deeply nested, multi-line messages.
        let prefix = ">".repeat(depth.min(32));
        for line in pending.split_inclusive('\n') {
            output.push_str(&prefix);
            output.push(' ');
            output.push_str(line);
        }
    }
    pending.clear();
}

fn render_markdown(source: &str, include_images: bool) -> Rendered {
    let mut images = Vec::new();
    let mut text = String::new();
    let mut html = String::new();
    let mut quoted_text = String::new();
    let mut quote_depth = 0;
    let mut link = None;
    let mut lists = Vec::new();
    let events = Parser::new_ext(
        source,
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH,
    )
    .filter_map(|event| {
        let event = match event {
            Event::Html(raw) | Event::InlineHtml(raw) => Event::Text(raw),
            Event::Start(Tag::Image { ref dest_url, .. }) => {
                let url = images.is_empty().then(|| image_url(dest_url)).flatten();
                let emit = include_images && url.is_some();
                images.push(url);
                if !emit {
                    return None;
                }
                event
            }
            Event::End(TagEnd::Image) => {
                let url = images.pop().flatten()?;
                text.push_str(" <");
                text.push_str(url.as_str());
                text.push('>');
                if !include_images {
                    return None;
                }
                event
            }
            other => other,
        };
        match &event {
            Event::Start(Tag::BlockQuote(_)) | Event::End(TagEnd::BlockQuote(_)) => {
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                flush_quote_lines(&mut quoted_text, &mut text, quote_depth);
                if matches!(event, Event::Start(_)) {
                    quote_depth += 1;
                } else {
                    quote_depth -= 1;
                }
            }
            Event::Text(s) | Event::Code(s) => text.push_str(s),
            Event::SoftBreak | Event::HardBreak => text.push('\n'),
            Event::Rule => {
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push_str("---\n");
            }
            Event::Start(Tag::List(start)) => {
                if !lists.is_empty() && !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                lists.push(*start);
            }
            Event::End(TagEnd::List(_)) => {
                lists.pop();
            }
            Event::Start(Tag::Item) => {
                let indent = lists.len().saturating_sub(1).min(32) * 2;
                text.extend(std::iter::repeat_n(' ', indent));
                match lists.last_mut() {
                    Some(Some(number)) => {
                        text.push_str(&format!("{number}. "));
                        *number = number.saturating_add(1);
                    }
                    _ => text.push_str("- "),
                }
            }
            Event::End(TagEnd::Item) if !text.ends_with('\n') => text.push('\n'),
            Event::Start(Tag::Link { dest_url, .. }) => link = Some((dest_url.clone(), text.len())),
            Event::End(TagEnd::Link) => {
                if let Some((url, start)) = link.take()
                    && &text[start..] != url.as_ref()
                    && ammonia::Url::parse(&url)
                        .is_ok_and(|parsed| matches!(parsed.scheme(), "https" | "http" | "mailto"))
                {
                    text.push_str(" <");
                    text.push_str(&url);
                    text.push('>');
                }
            }
            Event::End(TagEnd::TableCell) => text.push('\t'),
            Event::End(
                TagEnd::TableHead
                | TagEnd::TableRow
                | TagEnd::Heading(_)
                | TagEnd::Paragraph
                | TagEnd::CodeBlock,
            ) => text.push('\n'),
            _ => {}
        }
        Some(event)
    });
    html::push_html(&mut html, events);
    let safe = Builder::default()
        .url_relative(UrlRelative::Deny)
        .url_schemes(["http", "https", "mailto"].into_iter().collect())
        .attribute_filter(move |tag, name, value| {
            if tag == "img" && name == "src" {
                return include_images
                    .then(|| image_url(value))
                    .flatten()
                    .map(|url| std::borrow::Cow::Owned(url.to_string()));
            }
            Some(std::borrow::Cow::Borrowed(value))
        })
        .set_tag_attribute_value("table", "style", "border-collapse:collapse")
        .set_tag_attribute_value(
            "td",
            "style",
            "border:1px solid currentColor;padding:0.25em",
        )
        .set_tag_attribute_value(
            "th",
            "style",
            "border:1px solid currentColor;padding:0.25em",
        )
        .set_tag_attribute_value("pre", "style", "white-space:pre-wrap")
        .clean(&html)
        .to_string();
    if !quoted_text.is_empty() {
        quoted_text.push_str(&text);
        text = quoted_text;
    }
    Rendered { html: safe, text }
}

/// The caller validates envelope addresses. Blind recipients belong only to the envelope.
pub struct OutgoingMessage<'a> {
    pub source: &'a str,
    pub plain_text: bool,
    pub sender: &'a str,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub subject: &'a str,
    pub references: &'a [String],
}

pub struct DraftHeaders {
    pub bcc: Vec<String>,
    pub unfinished: Vec<(&'static str, String)>,
}

pub struct MessageWriter<W> {
    output: W,
    boundary: Option<String>,
}

impl<W: io::Write> MessageWriter<W> {
    pub fn begin(output: W, draft: OutgoingMessage<'_>, attachments: bool) -> io::Result<Self> {
        Self::write_body(output, draft, attachments, MessageBuilder::new(), None)
    }

    pub fn begin_document(output: W, draft: OutgoingMessage<'_>, html: &str) -> io::Result<Self> {
        let rendered = Rendered {
            text: draft.source.to_owned(),
            html: sanitize_received_html(html),
        };
        Self::write_body(output, draft, false, MessageBuilder::new(), Some(rendered))
    }

    pub fn begin_draft<'a>(
        output: W,
        draft: OutgoingMessage<'a>,
        attachments: bool,
        headers: DraftHeaders,
    ) -> io::Result<Self> {
        use mail_builder::headers::text::Text;
        let mut envelope = MessageBuilder::new().header("X-Unsent", Text::new("1"));
        if !headers.bcc.is_empty() {
            envelope = envelope.bcc(headers.bcc);
        }
        for (name, value) in headers.unfinished {
            // Keep incomplete input in its own address field without inventing a recipient.
            let group = mail_builder::headers::address::Address::new_group(Some(value), Vec::new());
            envelope = envelope.header(name, group);
        }
        Self::write_body(output, draft, attachments, envelope, None)
    }

    fn write_body<'a>(
        mut output: W,
        draft: OutgoingMessage<'a>,
        attachments: bool,
        envelope: MessageBuilder<'a>,
        rendered: Option<Rendered>,
    ) -> io::Result<Self> {
        use mail_builder::{
            headers::content_type::ContentType,
            mime::{MimePart, make_boundary},
        };
        let mut envelope = envelope.from(draft.sender).subject(draft.subject);
        if let Some(parent) = draft.references.last() {
            envelope = envelope
                .in_reply_to(parent.as_str())
                .references(draft.references);
        }
        if !draft.to.is_empty() {
            envelope = envelope.to(draft.to);
        }
        if !draft.cc.is_empty() {
            envelope = envelope.cc(draft.cc);
        }
        let boundary = attachments.then(|| make_boundary("_"));
        if let Some(value) = &boundary {
            envelope
                .header(
                    "Content-Type",
                    ContentType::new("multipart/mixed").attribute("boundary", value.as_str()),
                )
                .body(MimePart::raw(""))
                .write_to(&mut output)?;
            write!(output, "\r\n--{value}\r\n")?;
            envelope = MessageBuilder::new();
        }
        let body = if draft.plain_text {
            envelope.text_body(draft.source)
        } else {
            let rendered = rendered.unwrap_or_else(|| render_markdown(draft.source, true));
            envelope.text_body(rendered.text).html_body(rendered.html)
        };
        if attachments {
            body.write_body(&mut output)?;
        } else {
            body.write_to(&mut output)?;
        }
        Ok(Self { output, boundary })
    }

    pub fn attach(&mut self, name: &str, bytes: &[u8]) -> io::Result<()> {
        let boundary = self.boundary.as_ref().ok_or(io::ErrorKind::InvalidInput)?;
        write!(self.output, "\r\n--{boundary}\r\n")?;
        mail_builder::mime::MimePart::new("application/octet-stream", bytes)
            .attachment(name)
            .write_part(&mut self.output)?;
        Ok(())
    }

    pub fn finish(mut self) -> io::Result<()> {
        if let Some(boundary) = self.boundary {
            write!(self.output, "\r\n--{boundary}--\r\n")?;
        }
        self.output.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_images_require_consent_and_an_absolute_https_source() {
        for src in [
            "http://images.test/x",
            "/pixel",
            "//images.test/x",
            "cid:logo",
            "data:image/png;base64,AA",
            "https://user:pass@images.test/x",
        ] {
            let (html, found) = received_html(&format!("<img src='{src}'>"), true);
            assert!(!found && !html.contains("src="), "{src}");
        }
        let message = r#"<img src="https://images.test/logo?a=1&amp;b=2" alt="Logo" onerror="run()" srcset="https://other.test/y">"#;
        let (blocked, found) = received_html(message, false);
        assert!(found && blocked.contains("Logo") && !blocked.contains("src="));
        let (shown, found) = received_html(message, true);
        assert!(found && shown.contains("src=\"https://images.test/logo?a=1&amp;b=2\""));
        assert!(!shown.contains("onerror") && !shown.contains("srcset"));
    }

    #[test]
    fn received_html_keeps_formatting_without_navigation_or_resource_loads() {
        let input = r#"<meta http-equiv="refresh" content="0;url=https://example.org"><style>p{color:red}</style><script>test()</script><table background="https://example.org"><tr><td onclick="test()" style="color:red"><strong>Report</strong></td></tr></table><a href="https://example.org">Details</a><img srcset="https://example.org"><form><input></form>"#;
        let (html, has_images) = received_html(input, false);
        assert!(!has_images);
        assert!(html.contains("<td><strong>Report</strong></td>"));
        assert!(html.contains("Details"));
        for rejected in [
            "example.org",
            "test()",
            "style=",
            "<style",
            "src=",
            "<script",
            "<form",
            "<input",
            "<a ",
            "<meta",
            "onclick",
        ] {
            assert!(!html.contains(rejected), "{html}");
        }
    }

    #[test]
    fn delivery_includes_only_eligible_markdown_images() {
        let source = "![Photo](https://example.org/photo) ![local](/relative) ![private](https://user:pass@example.org/file) ![clear](http://example.org/file) ![inline](data:text/plain,x) <img src='https://example.org/raw'>";
        let sent = render_markdown(source, true);
        assert_eq!(sent.html.matches("<img ").count(), 1);
        assert!(sent.html.contains("src=\"https://example.org/photo\""));
        assert!(sent.html.contains("alt=\"Photo\""));
        assert!(sent.text.contains("Photo <https://example.org/photo>"));
        assert!(!sent.text.contains("user:pass"));
        assert_eq!(render(source).text, sent.text);
        assert!(!render(source).html.contains("<img"));
    }

    #[test]
    fn thematic_break_remains_visible_in_both_alternatives() {
        let rendered = render("Summary\n\n---\n\n> Details\n>\n> ***\n>\n> End");
        assert_eq!(rendered.text, "Summary\n---\n> Details\n> ---\n> End\n");
        assert_eq!(rendered.html.matches("<hr").count(), 2);
    }

    #[test]
    fn plain_alternative_keeps_nested_list_items_on_indented_lines() {
        let rendered = render("3. Parent\n   - First\n   - Second\n4. Next");
        assert_eq!(rendered.text, "3. Parent\n  - First\n  - Second\n4. Next\n");
    }

    #[test]
    fn plain_alternative_preserves_reply_quote_depth_and_boundaries() {
        let rendered = render("Reply\n\n> Earlier\n> line two\n>\n> > Original\n\nSignature");
        assert_eq!(
            rendered.text,
            "Reply\n> Earlier\n> line two\n>> Original\nSignature\n"
        );
        assert!(rendered.html.contains("<blockquote>"));
    }

    #[test]
    fn plain_alternative_preserves_mixed_case_links_and_prints_autolinks_once() {
        let message = render("[docs](HTTPS://example.org/Guide) and <https://example.org/contact>");
        assert!(message.text.contains("docs <HTTPS://example.org/Guide>"));
        assert_eq!(
            message.text.matches("https://example.org/contact").count(),
            1
        );
    }

    #[test]
    fn rendering_preserves_formatting_and_removes_active_resources() {
        let rendered = render(
            "## Notes\n\n1. **One**\n2. ~~Two~~\n\n|a|b|\n|-|-|\n|x|y|\n\n<img src='https://example.org/pixel'>\n\n![photo](https://example.org/image) [link](javascript:void) [doc](https://example.org/page)",
        );
        for tag in [
            "<h2>",
            "<strong>",
            "<del>",
            "<table style=\"border-collapse:collapse\">",
        ] {
            assert!(rendered.html.contains(tag), "{tag}");
        }
        assert!(!rendered.html.contains("<img"));
        assert!(!rendered.html.contains("href=\"javascript:"));
        assert!(rendered.text.contains("1. One"));
        assert!(rendered.text.contains("2. Two"));
        assert!(rendered.text.contains("doc <https://example.org/page>"));
    }
}

#[cfg(test)]
mod document_tests {
    #[test]
    fn editor_alignment_and_decorations_survive_sanitization() {
        let html = super::sanitize_received_html(
            r#"<h3 align="center" onclick="noop()"><u>Hello</u><strike>world</strike></h3><p align="invalid">end</p><script>bad()</script>"#,
        );
        assert!(html.contains(r#"<h3 align="center"><u>Hello</u><strike>world</strike></h3>"#));
        assert!(!html.contains("invalid") && !html.contains("onclick") && !html.contains("bad()"));
    }
}
