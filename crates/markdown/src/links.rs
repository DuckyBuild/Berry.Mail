//! Compare the visible URL of an HTML link with its destination without fetching it.
use ammonia::{Builder, Url, UrlRelative};
use html5ever::tokenizer::{BufferQueue, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer};
use std::cell::RefCell;

#[derive(Default)]
struct Links {
    current: Option<(Destination, String)>,
    impersonates_host: bool,
    warnings: Vec<(String, String)>,
}

fn web_host(url: &Url) -> Option<String> {
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str()?.trim_end_matches('.');
    (1..=253).contains(&host.len()).then(|| host.to_owned())
}

struct Destination {
    host: String,
    username_host: Option<String>,
}

fn destination(value: &str) -> Option<Destination> {
    let url = if value.starts_with("//") {
        Url::parse(&format!("https:{value}")).ok()?
    } else {
        Url::parse(value).ok()?
    };
    let host = web_host(&url)?;
    let username_host = match url::Host::parse(url.username()) {
        Ok(url::Host::Domain(name)) => {
            let name = name.trim_end_matches('.');
            name.contains('.').then(|| name.to_owned())
        }
        Ok(url::Host::Ipv4(address)) => Some(address.to_string()),
        _ => None,
    };
    Some(Destination {
        host,
        username_host,
    })
}

fn displayed_host(label: &str) -> Option<String> {
    let label = label.trim();
    if label.is_empty() || label.chars().any(char::is_whitespace) {
        return None;
    }
    if let Some(target) = destination(label) {
        return Some(target.host);
    }
    let authority = label.split(['/', '?', '#']).next()?;
    if !authority.contains('.') || authority.contains('@') {
        return None;
    }
    web_host(&Url::parse(&format!("https://{label}")).ok()?)
}

struct Sink(RefCell<Links>);

impl TokenSink for Sink {
    type Handle = ();

    fn process_token(&self, token: Token, _: u64) -> TokenSinkResult<()> {
        let mut links = self.0.borrow_mut();
        match token {
            Token::TagToken(tag)
                if tag.name == html5ever::local_name!("a") && tag.kind == TagKind::StartTag =>
            {
                links.current = tag
                    .attrs
                    .iter()
                    .find(|attr| attr.name.local == html5ever::local_name!("href"))
                    .and_then(|attr| destination(&attr.value))
                    .map(|host| (host, String::new()));
            }
            Token::CharacterTokens(text) => {
                if let Some((_, label)) = &mut links.current {
                    if label.len() + text.len() <= 2048 {
                        label.push_str(&text);
                    } else {
                        links.current = None;
                    }
                }
            }
            Token::TagToken(tag)
                if tag.name == html5ever::local_name!("a") && tag.kind == TagKind::EndTag =>
            {
                if let Some((target, label)) = links.current.take()
                    && let Some(shown) = displayed_host(&label)
                    && shown != target.host
                {
                    links.impersonates_host |=
                        target.username_host.as_deref() == Some(shown.as_str());
                    let pair = (shown, target.host);
                    if links.warnings.len() < 8 && !links.warnings.contains(&pair) {
                        links.warnings.push(pair);
                    }
                }
            }
            _ => {}
        }
        TokenSinkResult::Continue
    }
}

fn inspect_links(html: &str) -> Links {
    let mut end = html.len().min(128 * 1024);
    while !html.is_char_boundary(end) {
        end -= 1;
    }
    let prefix = &html[..end];
    if !prefix
        .as_bytes()
        .windows(2)
        .any(|w| w.eq_ignore_ascii_case(b"<a"))
    {
        return Links::default();
    }
    // Canonicalize malformed nesting, discard script/style contents and decode entities
    // before comparing. This intermediate document is never returned to the browser.
    let anchors = Builder::default()
        .tags(["a"].into_iter().collect())
        .generic_attributes(Default::default())
        .tag_attributes(
            [("a", ["href"].into_iter().collect())]
                .into_iter()
                .collect(),
        )
        .url_schemes(["https", "http"].into_iter().collect())
        .url_relative(UrlRelative::PassThrough)
        .link_rel(None)
        .clean(prefix)
        .to_string();
    let input = BufferQueue::default();
    input.push_back(anchors.into());
    let tokenizer = Tokenizer::new(Sink(RefCell::new(Links::default())), Default::default());
    let _ = tokenizer.feed(&input);
    tokenizer.end();
    tokenizer.sink.0.into_inner()
}

pub fn mismatched_link_hosts(html: &str) -> Vec<(String, String)> {
    inspect_links(html).warnings
}

/// The displayed host is repeated as URL user information before a different destination.
pub fn has_impersonating_link(html: &str) -> bool {
    inspect_links(html).impersonates_host
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compares_hosts_after_html_parsing_and_url_normalization() {
        let html = r#"<a href="https://ACTUAL.test/private?token=abc"><b>https://</b>view&#46;test/path</a>
            <a href="https://actual.test/again">view.test</a>
            <a href="https://bücher.test">xn--bcher-kva.test.</a>
            <a href="https://actual.test">Read more</a>
            <a href="javascript:void(0)">https://shown.test</a>
            <a href="//assets.test/path">store.test:8443/order</a>
            <a href="/internal">ignore.test</a>
            <script><a href="https://actual.test">script.test</a></script>
            <a href="https://trusted.test@elsewhere.test">trusted.test</a>"#;
        assert_eq!(
            mismatched_link_hosts(html),
            vec![
                ("view.test".into(), "actual.test".into()),
                ("store.test".into(), "assets.test".into()),
                ("trusted.test".into(), "elsewhere.test".into()),
            ]
        );
    }

    #[test]
    fn internationalized_link_labels_and_user_information_use_the_same_hostname() {
        assert!(has_impersonating_link(
            r#"<a href="https://bücher.test@orders.test/pay">bücher.test</a>"#
        ));
        assert!(has_impersonating_link(
            r#"<a href="https://shop%2Etest@orders.test/pay">shop.test</a>"#
        ));
        assert!(!has_impersonating_link(
            r#"<a href="https://reader@bücher.test/pay">bücher.test</a>"#
        ));
        assert!(!has_impersonating_link(
            r#"<a href="https://shop.test%2Fprofile@orders.test/pay">shop.test</a>"#
        ));
    }

    #[test]
    fn impersonation_check_continues_after_display_warning_limit() {
        let mut html: String = (0..8)
            .map(|n| format!(r#"<a href="https://tracker.test">{n}.test</a>"#))
            .collect();
        assert!(!has_impersonating_link(&html));
        html.push_str(r#"<a href="//Shop.Test&#64;other.test/path"><b>shop.test</b></a>"#);
        assert!(has_impersonating_link(&html));
        assert_eq!(mismatched_link_hosts(&html).len(), 8);
    }

    #[test]
    fn bounds_report_size_and_scanned_html() {
        let links: String = (0..16)
            .map(|i| format!(r#"<a href="https://target.test">{i}.test</a>"#))
            .collect();
        assert_eq!(mismatched_link_hosts(&links).len(), 8);
        let late = format!("{}한{links}", "a".repeat(128 * 1024 - 1));
        assert!(mismatched_link_hosts(&late).is_empty());
    }
}
