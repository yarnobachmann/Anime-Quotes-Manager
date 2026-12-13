//! Turns raw OCR lines into a quote draft. Never changes letter case or
//! punctuation inside words, so names, URLs and abbreviations survive.

#[derive(Debug, Default, PartialEq)]
pub struct Draft {
    pub quote: String,
    pub character: String,
    pub anime: String,
}

const WATERMARKS: &[&str] = &[
    "shutterstock", "quotefancy", "alamy", "gettyimages", "getty images", "dreamstime",
    "istock", "pinterest", "deviantart", "wallpapercave", "image id",
];

fn is_noise(line: &str) -> bool {
    let low = line.to_lowercase();
    if WATERMARKS.iter().any(|w| low.contains(w)) {
        return true;
    }
    // A lone web address or handle.
    let one_word = !low.contains(' ');
    if one_word && (low.starts_with("www.") || low.starts_with('@') || low.ends_with(".com") || low.ends_with(".net")) {
        return true;
    }
    !line.chars().any(char::is_alphanumeric)
}

/// "- Character, Anime" / "~ Character (Anime)" -> (character, anime)
fn attribution(line: &str) -> Option<(String, String)> {
    let rest = line.strip_prefix(['-', '–', '—', '~'])?;
    let rest = rest.trim_matches(['-', '–', '—', '~', ' ']);
    if rest.is_empty() || rest.split_whitespace().count() > 8 {
        return None;
    }
    if let Some((c, a)) = rest.split_once('(') {
        return Some((c.trim().into(), a.trim_end_matches(')').trim().into()));
    }
    // A comma without a space is usually a misread letter, not a separator.
    for sep in [", ", " - ", " – ", " | "] {
        if let Some((c, a)) = rest.split_once(sep) {
            return Some((c.trim().into(), a.trim().into()));
        }
    }
    Some((rest.into(), String::new()))
}

pub fn draft(lines: &[String]) -> Draft {
    let mut kept: Vec<String> = lines
        .iter()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty() && !is_noise(l))
        .collect();

    let mut out = Draft::default();
    // Quote posters often put "(Anime quotes)" under the name.
    let mut series = String::new();
    if kept.len() > 2 {
        if let Some(inner) = kept.last().and_then(|l| l.strip_prefix('(')?.strip_suffix(')')) {
            series = inner.trim_end_matches("quotes").trim_end_matches("Quotes").trim().to_string();
            kept.pop();
        }
    }
    if kept.len() > 1 {
        if let Some((c, a)) = kept.last().and_then(|l| attribution(l)) {
            out.character = c;
            out.anime = if a.is_empty() { series } else { a };
            kept.pop();
        }
    }

    for line in kept {
        if out.quote.ends_with('-') && line.starts_with(char::is_lowercase) {
            out.quote.pop(); // word hyphenated across lines
        } else if !out.quote.is_empty() {
            out.quote.push(' ');
        }
        out.quote.push_str(&line);
    }
    // A closing double quote is often read as a single one.
    if out.quote.starts_with(['"', '“']) {
        out.quote = out.quote.trim_end_matches(['\'', '’', ' ']).to_string();
    }
    out.quote = out.quote.trim_matches(['"', '“', '”', '«', '»', ' ']).to_string();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(lines: &[&str]) -> Draft {
        draft(&lines.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn keeps_case_abbreviations_and_addresses() {
        let q = d(&["I am Roronoa Zoro, e.g. the", "swordsman of U.S. fame"]).quote;
        assert_eq!(q, "I am Roronoa Zoro, e.g. the swordsman of U.S. fame");
    }

    #[test]
    fn drops_watermarks_and_reads_attribution() {
        let out = d(&["“People die when they are for-", "gotten”", "www.site.com", "shutterstock · 1424", "- Dr. Hiriluk, One Piece"]);
        assert_eq!(out.quote, "People die when they are forgotten");
        assert_eq!(out.character, "Dr. Hiriluk");
        assert_eq!(out.anime, "One Piece");
    }

    #[test]
    fn handles_text_read_from_real_posters() {
        let out = d(&["If You Don't Take Risks, You Can't", "Create A Future.", "- Monkey D Luffy-", "(one piece quotes)", "www.bestquotesfrom.com"]);
        assert_eq!(out.quote, "If You Don't Take Risks, You Can't Create A Future.");
        assert_eq!((out.character.as_str(), out.anime.as_str()), ("Monkey D Luffy", "one piece"));
        assert_eq!(d(&["\"NEVER LOSE SIGHT OF YOUR GOAL '"]).quote, "NEVER LOSE SIGHT OF YOUR GOAL");
        assert_eq!(d(&["Keep the Straw Hats'"]).quote, "Keep the Straw Hats'");
        let out = d(&["I'll be the pirate king", "- Monkey D.f,uffy -"]);
        assert_eq!((out.character.as_str(), out.anime.as_str()), ("Monkey D.f,uffy", ""));
    }

    #[test]
    fn empty_input_is_empty() {
        assert_eq!(d(&[]), Draft::default());
    }
}
