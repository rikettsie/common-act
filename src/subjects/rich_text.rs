//! A subject's description, lightly formatted (0054): blank lines separate
//! paragraphs, lines starting with `- ` make a list, `[text](address)` or
//! an address pasted as is make a link, `**text**` is bold and `*text*`
//! italic. Nothing else is interpreted, and
//! nothing here produces HTML: the templates write the text, escaped, and
//! the links, whose addresses are checked here.

/// A paragraph or a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Block {
    /// Whether the lines are the items of a list.
    pub(crate) list: bool,
    /// One line per item for a list; one line for a paragraph.
    pub(crate) lines: Vec<Vec<Inline>>,
}

/// A piece of text, a link if `href` is set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Inline {
    pub(crate) text: String,
    pub(crate) href: Option<String>,
    /// A link to another site: it opens in a new tab.
    pub(crate) external: bool,
    pub(crate) bold: bool,
    pub(crate) italic: bool,
}

impl Inline {
    fn text(text: String) -> Self {
        Self {
            text,
            href: None,
            external: false,
            bold: false,
            italic: false,
        }
    }
}

/// The description `text`, as blocks to display.
pub(crate) fn blocks(text: &str) -> Vec<Block> {
    let text = text.replace("\r\n", "\n");
    let mut blocks = Vec::new();
    for chunk in text.split("\n\n") {
        let mut paragraph: Vec<&str> = Vec::new();
        let mut items: Vec<&str> = Vec::new();
        for line in chunk.lines().map(str::trim).filter(|line| !line.is_empty()) {
            match line.strip_prefix("- ") {
                Some(item) => {
                    flush_paragraph(&mut blocks, &mut paragraph);
                    items.push(item.trim());
                }
                None => {
                    flush_list(&mut blocks, &mut items);
                    paragraph.push(line);
                }
            }
        }
        flush_paragraph(&mut blocks, &mut paragraph);
        flush_list(&mut blocks, &mut items);
    }
    blocks
}

fn flush_paragraph(blocks: &mut Vec<Block>, lines: &mut Vec<&str>) {
    if !lines.is_empty() {
        blocks.push(Block {
            list: false,
            lines: vec![inlines(&lines.join(" "))],
        });
        lines.clear();
    }
}

fn flush_list(blocks: &mut Vec<Block>, items: &mut Vec<&str>) {
    if !items.is_empty() {
        blocks.push(Block {
            list: true,
            lines: items.iter().map(|item| inlines(item)).collect(),
        });
        items.clear();
    }
}

/// The description as plain paragraphs, for an email's text: a list item
/// reads `- item`, a link `text (address)`.
pub(crate) fn plain_paragraphs(text: &str) -> Vec<String> {
    blocks(text)
        .iter()
        .map(|block| {
            let lines: Vec<String> = block
                .lines
                .iter()
                .map(|line| {
                    let text: String = line.iter().map(plain).collect();
                    if block.list {
                        format!("- {text}")
                    } else {
                        text
                    }
                })
                .collect();
            lines.join("\n")
        })
        .collect()
}

fn plain(inline: &Inline) -> String {
    match &inline.href {
        Some(href) if *href != inline.text => format!("{} ({href})", inline.text),
        _ => inline.text.clone(),
    }
}

/// Characters that end a sentence rather than an address pasted as is.
const TRAILING_PUNCTUATION: &[char] = &['.', ',', ';', ':', '!', '?', ')', '»', '"', '\''];

/// The text and links of one line.
fn inlines(line: &str) -> Vec<Inline> {
    let mut found: Vec<Inline> = Vec::new();
    let mut text = String::new();
    let mut rest = line;
    while let Some(next) = rest.chars().next() {
        if let Some((styled, after)) = emphasis(rest) {
            if !text.is_empty() {
                found.push(Inline::text(std::mem::take(&mut text)));
            }
            found.extend(styled);
            rest = after;
        } else if let Some((link, after)) =
            markdown_link(rest).or_else(|| bare_address(rest, &text))
        {
            if !text.is_empty() {
                found.push(Inline::text(std::mem::take(&mut text)));
            }
            found.push(link);
            rest = after;
        } else {
            text.push(next);
            rest = &rest[next.len_utf8()..];
        }
    }
    if !text.is_empty() {
        found.push(Inline::text(text));
    }
    found
}

/// `**bold**` or `*italic*` at the start of `rest`, with what follows. The
/// text inside may hold links; it must not start or end with a space, so
/// that `5 * 3` stays as typed.
fn emphasis(rest: &str) -> Option<(Vec<Inline>, &str)> {
    let (marker, bold) = if rest.starts_with("**") {
        ("**", true)
    } else if rest.starts_with('*') {
        ("*", false)
    } else {
        return None;
    };
    let inside = &rest[marker.len()..];
    let end = inside.find(marker)?;
    let content = &inside[..end];
    let spaced = content.starts_with(char::is_whitespace) || content.ends_with(char::is_whitespace);
    if content.is_empty() || spaced || (!bold && content.contains('*')) {
        return None;
    }
    let styled = inlines(content)
        .into_iter()
        .map(|inline| Inline {
            bold: inline.bold || bold,
            italic: inline.italic || !bold,
            ..inline
        })
        .collect();
    Some((styled, &inside[end + marker.len()..]))
}

/// `[text](address)` at the start of `rest`, and what follows it.
fn markdown_link(rest: &str) -> Option<(Inline, &str)> {
    let inside = rest.strip_prefix('[')?;
    let (label, after_label) = inside.split_once("](")?;
    let (address, after) = after_label.split_once(')')?;
    let label = label.trim();
    if label.is_empty() || label.contains(['[', ']']) {
        return None;
    }
    let link = link(label.to_owned(), address.trim())?;
    Some((link, after))
}

/// An address pasted as is at the start of `rest`, when it starts a word.
fn bare_address<'a>(rest: &'a str, before: &str) -> Option<(Inline, &'a str)> {
    if !(rest.starts_with("https://") || rest.starts_with("http://")) {
        return None;
    }
    if before
        .chars()
        .last()
        .is_some_and(|c| !c.is_whitespace() && c != '(')
    {
        return None;
    }
    let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
    let address = rest[..end].trim_end_matches(TRAILING_PUNCTUATION);
    let link = link(address.to_owned(), address)?;
    Some((link, &rest[address.len()..]))
}

/// A link to `address` shown as `text`, if the address is one we accept:
/// a web page, an email address, or a page of this site.
fn link(text: String, address: &str) -> Option<Inline> {
    let web = ["https://", "http://"].iter().any(|scheme| {
        address
            .strip_prefix(scheme)
            .is_some_and(|host| !host.is_empty())
    });
    let mail = address
        .strip_prefix("mailto:")
        .is_some_and(|to| to.contains('@'));
    let internal = address.starts_with('/') && !address.starts_with("//");
    let clean = !address.chars().any(|c| c.is_whitespace() || c.is_control());
    ((web || mail || internal) && clean).then(|| Inline {
        text,
        href: Some(address.to_owned()),
        external: web,
        bold: false,
        italic: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link_to(text: &str, href: &str, external: bool) -> Inline {
        Inline {
            href: Some(href.to_owned()),
            external,
            ..Inline::text(text.to_owned())
        }
    }

    fn text(text: &str) -> Inline {
        Inline::text(text.to_owned())
    }

    #[test]
    fn a_markdown_link_becomes_a_link() {
        assert_eq!(
            inlines("Voir [l'étape 2](/subjects/abc) et [SOLiHA](https://soliha.example)."),
            vec![
                text("Voir "),
                link_to("l'étape 2", "/subjects/abc", false),
                text(" et "),
                link_to("SOLiHA", "https://soliha.example", true),
                text("."),
            ]
        );
    }

    #[test]
    fn a_pasted_address_becomes_a_link_without_its_final_punctuation() {
        assert_eq!(
            inlines("Lire https://example.org/page, puis (https://example.org)."),
            vec![
                text("Lire "),
                link_to("https://example.org/page", "https://example.org/page", true),
                text(", puis ("),
                link_to("https://example.org", "https://example.org", true),
                text(")."),
            ]
        );
    }

    #[test]
    fn only_web_mail_and_internal_addresses_are_links() {
        for refused in [
            "[clic](javascript:alert(1))",
            "[x](//evil.example)",
            "[x](ftp://example.org)",
            "[x](mailto:nobody)",
            "[x](https://)",
        ] {
            assert!(
                inlines(refused).iter().all(|inline| inline.href.is_none()),
                "{refused}"
            );
        }
        // An empty label is no Markdown link; the address alone still is one.
        assert_eq!(
            inlines("[](https://example.org)"),
            vec![
                text("[]("),
                link_to("https://example.org", "https://example.org", true),
                text(")"),
            ]
        );
        assert_eq!(
            inlines("[écrire](mailto:contact@example.org)"),
            vec![link_to("écrire", "mailto:contact@example.org", false)]
        );
    }

    #[test]
    fn html_stays_text() {
        let found = inlines("<script>alert(1)</script> [<b>x</b>](https://example.org)");
        assert_eq!(found[0], text("<script>alert(1)</script> "));
        assert_eq!(
            found[1].text, "<b>x</b>",
            "escaped by the template, never interpreted"
        );
    }

    #[test]
    fn dash_lines_make_a_list_even_right_after_a_sentence() {
        let found = blocks("Cette étape consiste à :\n- mettre à jour ;\n- corriger.\n\nFin.");
        assert_eq!(found.len(), 3);
        assert_eq!(
            found[0],
            Block {
                list: false,
                lines: vec![vec![text("Cette étape consiste à :")]]
            }
        );
        assert_eq!(
            found[1],
            Block {
                list: true,
                lines: vec![vec![text("mettre à jour ;")], vec![text("corriger.")]]
            }
        );
        assert!(!found[2].list);
    }

    #[test]
    fn lines_of_a_paragraph_are_joined_and_blank_lines_separate_them() {
        let found = blocks("Une\nphrase.\r\n\r\nDeux.");
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].lines, vec![vec![text("Une phrase.")]]);
    }

    #[test]
    fn double_stars_make_bold_and_single_stars_italic() {
        let found = inlines("Un **point important** et une *nuance*, voir **[ici](/aide)**.");
        let bold_text = Inline {
            bold: true,
            ..text("point important")
        };
        let italic_text = Inline {
            italic: true,
            ..text("nuance")
        };
        let bold_link = Inline {
            bold: true,
            ..link_to("ici", "/aide", false)
        };
        assert_eq!(
            found,
            vec![
                text("Un "),
                bold_text,
                text(" et une "),
                italic_text,
                text(", voir "),
                bold_link,
                text("."),
            ]
        );
    }

    #[test]
    fn stars_without_a_closing_one_or_around_spaces_stay_as_typed() {
        for typed in ["5 * 3 * 2", "un *seul", "** pas gras **", "a**b"] {
            let found = inlines(typed);
            assert!(
                found.iter().all(|inline| !inline.bold && !inline.italic),
                "{typed}: {found:?}"
            );
        }
    }

    #[test]
    fn plain_paragraphs_spell_out_links_and_items() {
        assert_eq!(
            plain_paragraphs("Voir [le site](https://example.org) :\n- un\n- deux"),
            vec![
                "Voir le site (https://example.org) :".to_owned(),
                "- un\n- deux".to_owned()
            ]
        );
    }
}
