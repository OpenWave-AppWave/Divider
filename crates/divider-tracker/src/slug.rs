//! Branch names `<KEY>-<slug>` (research R7): the title folded to ASCII,
//! lower case, other characters as `-`, at most 40 characters cut at a `-`.

use divider_proto::task::{IssueRef, Tracker};

/// Longest slug.
const SLUG_MAX: usize = 40;

/// The suggested branch of `issue` with `title`.
pub fn branch_for(issue: &IssueRef, title: &str) -> String {
    branch(&prefix(issue), title)
}

/// The branch prefix: the Jira key, or the GitHub issue number.
pub fn prefix(issue: &IssueRef) -> String {
    match issue.tracker {
        Tracker::Jira => issue.key.clone(),
        Tracker::Github => issue
            .key
            .rsplit_once('#')
            .map_or(issue.key.as_str(), |(_, n)| n)
            .to_owned(),
    }
}

/// `<prefix>-<slug>`, or `prefix` alone when the title has no usable letters.
pub fn branch(prefix: &str, title: &str) -> String {
    let s = slug(title);
    if s.is_empty() {
        prefix.to_owned()
    } else {
        format!("{prefix}-{s}")
    }
}

/// The title's slug.
pub fn slug(title: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    let mut buf = [0u8; 4];
    for c in title.chars() {
        let folded: &str = if c.is_ascii() {
            c.encode_utf8(&mut buf)
        } else {
            fold(c)
        };
        if folded.is_empty() {
            dash = true;
            continue;
        }
        for f in folded.chars() {
            if f.is_ascii_alphanumeric() {
                if dash && !out.is_empty() {
                    out.push('-');
                }
                dash = false;
                out.push(f.to_ascii_lowercase());
            } else {
                dash = true;
            }
        }
    }
    if out.len() > SLUG_MAX {
        let cut = &out[..=SLUG_MAX];
        match cut.rfind('-') {
            Some(i) if i > 0 => out.truncate(i),
            _ => out.truncate(SLUG_MAX),
        }
    }
    out.trim_end_matches('-').to_owned()
}

/// ASCII for a non-ASCII character: Latin-1 and Latin Extended-A letters
/// to their base letters, anything else empty.
fn fold(c: char) -> &'static str {
    match c {
        'À'..='Å' | 'Ā' | 'Ă' | 'Ą' => "A",
        'à'..='å' | 'ā' | 'ă' | 'ą' => "a",
        'Æ' => "AE",
        'æ' => "ae",
        'Ç' | 'Ć' | 'Ĉ' | 'Ċ' | 'Č' => "C",
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => "c",
        'Ð' | 'Ď' | 'Đ' => "D",
        'ð' | 'ď' | 'đ' => "d",
        'È'..='Ë' | 'Ē' | 'Ĕ' | 'Ė' | 'Ę' | 'Ě' => "E",
        'è'..='ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => "e",
        'Ĝ' | 'Ğ' | 'Ġ' | 'Ģ' => "G",
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => "g",
        'Ĥ' | 'Ħ' => "H",
        'ĥ' | 'ħ' => "h",
        'Ì'..='Ï' | 'Ĩ' | 'Ī' | 'Ĭ' | 'Į' | 'İ' => "I",
        'ì'..='ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => "i",
        'Ĳ' => "IJ",
        'ĳ' => "ij",
        'Ĵ' => "J",
        'ĵ' => "j",
        'Ķ' => "K",
        'ķ' | 'ĸ' => "k",
        'Ĺ' | 'Ļ' | 'Ľ' | 'Ŀ' | 'Ł' => "L",
        'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => "l",
        'Ñ' | 'Ń' | 'Ņ' | 'Ň' | 'Ŋ' => "N",
        'ñ' | 'ń' | 'ņ' | 'ň' | 'ŉ' | 'ŋ' => "n",
        'Ò'..='Ö' | 'Ø' | 'Ō' | 'Ŏ' | 'Ő' => "O",
        'ò'..='ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => "o",
        'Œ' => "OE",
        'œ' => "oe",
        'Ŕ' | 'Ŗ' | 'Ř' => "R",
        'ŕ' | 'ŗ' | 'ř' => "r",
        'Ś' | 'Ŝ' | 'Ş' | 'Š' => "S",
        'ś' | 'ŝ' | 'ş' | 'š' | 'ſ' => "s",
        'ß' => "ss",
        'Ţ' | 'Ť' | 'Ŧ' => "T",
        'ţ' | 'ť' | 'ŧ' => "t",
        'Þ' => "TH",
        'þ' => "th",
        'Ù'..='Ü' | 'Ũ' | 'Ū' | 'Ŭ' | 'Ů' | 'Ű' | 'Ų' => "U",
        'ù'..='ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => "u",
        'Ŵ' => "W",
        'ŵ' => "w",
        'Ý' | 'Ŷ' | 'Ÿ' => "Y",
        'ý' | 'ÿ' | 'ŷ' => "y",
        'Ź' | 'Ż' | 'Ž' => "Z",
        'ź' | 'ż' | 'ž' => "z",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slug_table() {
        let cases = [
            (
                "Login redirects to a blank page",
                "login-redirects-to-a-blank-page",
            ),
            (
                "Popraw przekierowanie po zalogowaniu",
                "popraw-przekierowanie-po-zalogowaniu",
            ),
            ("Zażółć gęślą jaźń", "zazolc-gesla-jazn"),
            ("ŁÓDŹ Ś", "lodz-s"),
            ("Straße & Œuvre — Ærø", "strasse-oeuvre-aero"),
            ("  --Fix: (bug) #12!! ", "fix-bug-12"),
            ("🚀 Ship it 🎉", "ship-it"),
            ("日本語のタイトル", ""),
            ("", ""),
            (
                "This title is far too long to be used as a branch name in full",
                "this-title-is-far-too-long-to-be-used-as",
            ),
            (
                "Averyveryveryveryveryveryveryveryveryverylongword x",
                "averyveryveryveryveryveryveryveryveryver",
            ),
        ];
        for (title, want) in cases {
            let got = slug(title);
            assert_eq!(got, want, "{title}");
            assert!(got.len() <= SLUG_MAX);
        }
    }

    #[test]
    fn branch_names() {
        assert_eq!(branch("PROJ-12", "Fix login"), "PROJ-12-fix-login");
        assert_eq!(branch("PROJ-12", "日本語"), "PROJ-12");
        let gh = IssueRef {
            tracker: Tracker::Github,
            account: "github.com".into(),
            key: "o/r#42".into(),
            url: String::new(),
        };
        assert_eq!(branch_for(&gh, "Crash on start"), "42-crash-on-start");
    }
}
