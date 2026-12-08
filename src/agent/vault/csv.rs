//! The password CSV Edge and Chrome export (`name,url,username,password[,note]`; Firefox's has
//! `url,username,password,…` in another order): fields quoted or not, quotes doubled inside
//! quotes, commas and line breaks inside quotes, CRLF or LF, a byte-order mark.

use zeroize::Zeroizing;

/// One sign-in from the file. The password is wiped when it's dropped.
pub struct Row {
    pub url: String,
    pub username: String,
    pub password: Zeroizing<String>,
}

/// The rows with a url and a password; how many others were skipped. None if the file has no
/// header naming url and password columns.
pub fn sign_ins(text: &str) -> Option<(Vec<Row>, usize)> {
    let records = parse(text);
    let mut it = records.into_iter();
    let header: Vec<String> = it.next()?.iter().map(|h| h.trim().to_ascii_lowercase()).collect();
    let col = |names: &[&str]| header.iter().position(|h| names.contains(&h.as_str()));
    let url = col(&["url", "origin", "website", "login_uri", "login url"])?;
    let password = col(&["password", "login_password"])?;
    let username = col(&["username", "login_username", "user", "email"]);
    let (mut rows, mut skipped) = (Vec::new(), 0);
    for rec in it {
        if rec.iter().all(|f| f.trim().is_empty()) {
            continue;
        }
        let get = |i: Option<usize>| i.and_then(|i| rec.get(i)).map(|s| s.to_string()).unwrap_or_default();
        let row = Row { url: get(Some(url)).trim().to_string(), username: get(username).trim().to_string(), password: Zeroizing::new(get(Some(password))) };
        if row.url.is_empty() || row.password.is_empty() {
            skipped += 1;
        } else {
            rows.push(row);
        }
    }
    Some((rows, skipped))
}

/// Every record's fields. The values are wiped when dropped (they hold passwords).
fn parse(text: &str) -> Vec<Vec<Zeroizing<String>>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut records = Vec::new();
    let mut record: Vec<Zeroizing<String>> = Vec::new();
    let mut field = Zeroizing::new(String::new());
    let (mut quoted, mut any) = (false, false);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => quoted = false,
                c => field.push(c),
            }
            continue;
        }
        match c {
            '"' => {
                quoted = true;
                any = true;
            }
            ',' => {
                record.push(std::mem::replace(&mut field, Zeroizing::new(String::new())));
                any = true;
            }
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' | '\r' => {
                if any || !field.is_empty() {
                    record.push(std::mem::replace(&mut field, Zeroizing::new(String::new())));
                    records.push(std::mem::take(&mut record));
                }
                any = false;
            }
            c => {
                field.push(c);
                any = true;
            }
        }
    }
    if any || !field.is_empty() {
        record.push(field);
        records.push(record);
    }
    records
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(text: &str) -> Vec<Vec<String>> {
        parse(text).into_iter().map(|r| r.iter().map(|f| f.to_string()).collect()).collect()
    }

    #[test]
    fn quotes_commas_and_line_breaks() {
        assert_eq!(fields("a,b\n1,2\n"), vec![vec!["a", "b"], vec!["1", "2"]]);
        assert_eq!(fields("a,b\r\n\"x, y\",\"say \"\"hi\"\"\"\r\n"), vec![vec!["a", "b"], vec!["x, y", "say \"hi\""]]);
        assert_eq!(fields("a,b\n\"line\nbreak\",z"), vec![vec!["a", "b"], vec!["line\nbreak", "z"]]);
        assert_eq!(fields("\u{feff}a,,c\n,,\n"), vec![vec!["a", "", "c"], vec!["", "", ""]]);
        assert_eq!(fields(""), Vec::<Vec<String>>::new());
        assert_eq!(fields("\n\n"), Vec::<Vec<String>>::new());
    }

    #[test]
    fn edge_chrome_and_firefox_exports() {
        let edge = "name,url,username,password\r\ngithub.com,https://github.com/login,octo-me,\"pa,ss\"\"word\"\r\n";
        let (rows, skipped) = sign_ins(edge).unwrap();
        assert_eq!((rows.len(), skipped), (1, 0));
        assert_eq!((rows[0].url.as_str(), rows[0].username.as_str(), rows[0].password.as_str()), ("https://github.com/login", "octo-me", "pa,ss\"word"));
        let chrome = "name,url,username,password,note\nx,https://a.example,me,pw1,\"a note, with commas\"\n";
        assert_eq!(sign_ins(chrome).unwrap().0[0].password.as_str(), "pw1");
        let firefox = "\"url\",\"username\",\"password\",\"httpRealm\",\"formActionOrigin\",\"guid\"\n\"https://b.example\",\"you\",\"pw2\",,\"https://b.example\",\"{1}\"\n";
        let (rows, _) = sign_ins(firefox).unwrap();
        assert_eq!((rows[0].url.as_str(), rows[0].username.as_str(), rows[0].password.as_str()), ("https://b.example", "you", "pw2"));
    }

    #[test]
    fn rows_missing_what_they_need_are_skipped() {
        // No password, no url, a short row, a blank line; a missing username is fine.
        let text = "name,url,username,password\na,https://a.example,me,\nb,,me,pw\nc,https://c.example\n\nd,https://d.example,,pw4\n";
        let (rows, skipped) = sign_ins(text).unwrap();
        assert_eq!(skipped, 3);
        assert_eq!((rows.len(), rows[0].url.as_str(), rows[0].username.as_str()), (1, "https://d.example", ""));
        // A file that isn't a password export.
        assert!(sign_ins("a,b,c\n1,2,3\n").is_none());
        assert!(sign_ins("").is_none());
    }
}
