//! What the toolbar's page button knows about the page in a card (spec 22): on pages a site
//! skill understands, the button names the item ("Handle this email") and offers a few prompts.
//!
//! This is the small interface site skills (05) plug into with their `page_kind` hook. Until
//! they exist, it knows Gmail by its addresses: a thread is an item, the rest of Gmail shows
//! the icon only, and other sites get no button.

/// The item on a page, for the page button.
#[derive(Clone, Debug, PartialEq)]
pub struct PageItem {
    /// What it is, for the agent ("email thread"); `None` when the page as a whole is the
    /// context (the button shows its icon only).
    pub kind: Option<&'static str>,
    /// The button's words ("Handle this email"), or "" for the icon only.
    pub label: &'static str,
    /// The item's title (an email's subject), from the page's title.
    pub title: String,
    /// Suggested prompts, shown as chips in the panel.
    pub prompts: &'static [&'static str],
}

/// The item on the page at `url` with `title`, if a site skill knows the page.
pub fn page_kind(url: &str, title: &str) -> Option<PageItem> {
    let rest = url.strip_prefix("https://mail.google.com/mail/")?;
    let fragment = rest.split_once('#').map_or("", |(_, f)| f);
    let parts: Vec<&str> = fragment.split('/').collect();
    let thread = parts.len() >= 2 && parts.last().is_some_and(|id| id.len() >= 16 && id.chars().all(|c| c.is_ascii_alphanumeric()));
    Some(if thread {
        PageItem {
            kind: Some("email thread"),
            label: "Handle this email",
            title: gmail_subject(title),
            prompts: &["Draft a reply", "Label it", "Summarise the thread"],
        }
    } else {
        PageItem { kind: None, label: "", title: String::new(), prompts: &["Triage my inbox", "Summarise my unread email"] }
    })
}

/// "Re: Invoice - me@example.com - Gmail" → "Re: Invoice".
fn gmail_subject(title: &str) -> String {
    let Some(head) = title.strip_suffix(" - Gmail") else { return title.trim().to_string() };
    match head.rsplit_once(" - ") {
        Some((subject, account)) if account.contains('@') => subject.trim().to_string(),
        _ => head.trim().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gmail_thread_is_an_email() {
        let item = page_kind("https://mail.google.com/mail/u/0/#inbox/FMfcgzQXJWDrxyzABCDE", "Re: Invoice - Q3 - me@example.com - Gmail").unwrap();
        assert_eq!(item.kind, Some("email thread"));
        assert_eq!(item.label, "Handle this email");
        assert_eq!(item.title, "Re: Invoice - Q3");
        assert_eq!(item.prompts, &["Draft a reply", "Label it", "Summarise the thread"]);
        for url in ["https://mail.google.com/mail/u/1/#label/Work+stuff/FMfcgzQXJWDrxyzABCDE", "https://mail.google.com/mail/u/0/#search/invoice/FMfcgzQXJWDrxyzABCDE"] {
            assert_eq!(page_kind(url, "x").unwrap().label, "Handle this email", "{url}");
        }
    }

    #[test]
    fn the_rest_of_gmail_shows_the_icon_only() {
        for url in ["https://mail.google.com/mail/u/0/#inbox", "https://mail.google.com/mail/u/0/#label/Work", "https://mail.google.com/mail/u/0/", "https://mail.google.com/mail/u/0/#inbox/p2"] {
            let item = page_kind(url, "Inbox (3) - me@example.com - Gmail").unwrap();
            assert_eq!((item.kind, item.label), (None, ""), "{url}");
        }
    }

    #[test]
    fn other_sites_have_no_button() {
        for url in ["https://example.com/", "https://mail.google.com.evil.example/mail/#inbox/FMfcgzQXJWDrxyzABCDE", "http://mail.google.com/mail/#inbox/FMfcgzQXJWDrxyzABCDE", "https://accounts.google.com/"] {
            assert_eq!(page_kind(url, ""), None, "{url}");
        }
    }

    #[test]
    fn subjects() {
        assert_eq!(gmail_subject("Hello - a@b.c - Gmail"), "Hello");
        assert_eq!(gmail_subject("No account - Gmail"), "No account");
        assert_eq!(gmail_subject("Plain"), "Plain");
    }
}
