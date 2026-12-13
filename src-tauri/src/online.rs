//! Everything that touches the network. Each call is user-initiated, and each
//! service is used through its public API.

use crate::db::Result;
use crate::library::MAX_BYTES;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::Read;
use std::time::Duration;

const AGENT: &str = concat!("anime-quote-manager/", env!("CARGO_PKG_VERSION"));

fn client() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(30))
        .user_agent(AGENT)
        .build()
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Found {
    pub quote: String,
    pub character: String,
    pub anime: String,
    /// Where it was found.
    pub source: &'static str,
}

const ANIMECHAN: &str = "https://animechan.io";
const YURIPPE: &str = "https://yurippe.vercel.app";

#[derive(Serialize, Debug)]
pub struct Quotes {
    pub quotes: Vec<Found>,
    /// Another page can be asked for.
    pub more: bool,
}

fn found(v: &Value) -> Option<Found> {
    let f = Found {
        quote: text(&v["content"]).trim().to_string(),
        character: text(&v["character"]["name"]),
        anime: text(&v["anime"]["name"]),
        source: ANIMECHAN,
    };
    (!f.quote.is_empty()).then_some(f)
}

/// `data` is one quote for /random and a list otherwise.
pub fn parse_quotes(v: &Value) -> Vec<Found> {
    match &v["data"] {
        Value::Array(list) => list.iter().filter_map(found).collect(),
        one => found(one).into_iter().collect(),
    }
}

fn animechan(request: ureq::Request) -> Result<Vec<Found>> {
    match request.call() {
        Ok(response) => {
            let v: Value = response
                .into_json()
                .map_err(|e| format!("Animechan sent an unreadable answer: {e}"))?;
            Ok(parse_quotes(&v))
        }
        // Unknown names and pages past the end.
        Err(ureq::Error::Status(404, _)) => Ok(Vec::new()),
        Err(ureq::Error::Status(429, _)) => Err(
            "Animechan's free limit of 100 searches a day is used up. It frees up 24 hours after the first search.".into(),
        ),
        Err(e) => Err(format!("Animechan is unreachable: {e}")),
    }
}

fn animechan_page(character: &str, anime: &str, page: u32) -> Result<Vec<Found>> {
    let mut request = client()
        .get("https://api.animechan.io/v1/quotes")
        .query("page", &page.to_string());
    for (key, value) in [("character", character), ("anime", anime)] {
        if !value.is_empty() {
            request = request.query(key, value);
        }
    }
    animechan(request)
}

/// Keeps the Yurippe quotes that match what was asked. `titles` holds the
/// names the anime goes by, and is empty when none was given.
pub fn parse_yurippe(v: &Value, character: &str, titles: &[String]) -> Vec<Found> {
    let who = plain(character);
    let titles: Vec<String> = titles.iter().map(|t| plain(t)).filter(|t| !t.is_empty()).collect();
    v.as_array()
        .into_iter()
        .flatten()
        .map(|q| Found {
            quote: text(&q["quote"]).trim().to_string(),
            character: text(&q["character"]),
            anime: text(&q["show"]),
            source: YURIPPE,
        })
        .filter(|f| !f.quote.is_empty() && plain(&f.character).contains(&who))
        .filter(|f| titles.is_empty() || titles.iter().any(|t| plain(&f.anime).contains(t)))
        .collect()
}

fn yurippe(key: &str, value: &str) -> Result<Value> {
    match client()
        .get("https://yurippe.vercel.app/api/quotes")
        .query(key, value)
        .call()
    {
        Ok(r) => r
            .into_json()
            .map_err(|e| format!("Yurippe sent an unreadable answer: {e}")),
        Err(ureq::Error::Status(404, _)) => Ok(Value::Null),
        Err(e) => Err(format!("Yurippe is unreachable: {e}")),
    }
}

/// Everything Yurippe has, which it sends in one go.
fn yurippe_all(character: &str, anime: &str) -> Result<Vec<Found>> {
    let titles = if anime.is_empty() { Vec::new() } else { titles(anime) };
    if !character.is_empty() {
        return Ok(parse_yurippe(&yurippe("character", character)?, character, &titles));
    }
    for title in &titles {
        let found = parse_yurippe(&yurippe("show", title)?, "", &titles);
        if !found.is_empty() {
            return Ok(found);
        }
    }
    Ok(Vec::new())
}

/// Adds quotes, leaving out ones already listed.
fn merge(list: &mut Vec<Found>, new: Vec<Found>) {
    for f in new {
        let key = plain(&f.quote);
        if !list.iter().any(|x| plain(&x.quote) == key) {
            list.push(f);
        }
    }
}

/// Give a character, an anime, or both to tell apart characters who share a
/// name. Page 1 asks both services; later pages continue with Animechan.
pub fn quotes(character: &str, anime: &str, page: u32) -> Result<Quotes> {
    let (character, anime, page) = (character.trim(), anime.trim(), page.max(1));
    let chan = animechan_page(character, anime, page);
    let more = matches!(&chan, Ok(list) if list.len() == 5);
    let yuri = if page == 1 {
        yurippe_all(character, anime)
    } else {
        Ok(Vec::new())
    };
    let mut quotes = Vec::new();
    let error = match chan {
        Ok(list) => {
            merge(&mut quotes, list);
            yuri.as_ref().err().cloned()
        }
        Err(e) => Some(e),
    };
    merge(&mut quotes, yuri.unwrap_or_default());
    // One service failing is fine as long as the other answered.
    match error {
        Some(e) if quotes.is_empty() => Err(e),
        _ => Ok(Quotes { quotes, more }),
    }
}

pub fn random_quote() -> Result<Vec<Found>> {
    animechan(client().get("https://api.animechan.io/v1/quotes/random"))
}

#[derive(Serialize, Debug)]
pub struct Art {
    pub url: String,
    pub thumb: String,
    pub page: String,
    pub title: String,
    pub source: &'static str,
    /// Wider than it is tall, so it fills a landscape picture.
    pub wide: bool,
}

/// Wallhaven and Safebooru send sizes as numbers or as strings.
fn number(v: &Value) -> u64 {
    v.as_u64()
        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        .unwrap_or(0)
}

fn usable(a: &Art) -> bool {
    a.url.starts_with("https://") && a.thumb.starts_with("https://")
}

pub fn parse_wallhaven(v: &Value) -> Vec<Art> {
    v["data"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|w| Art {
            url: text(&w["path"]),
            thumb: text(&w["thumbs"]["small"]),
            page: text(&w["url"]),
            title: format!("Wallpaper {}", text(&w["resolution"])),
            source: "Wallhaven",
            wide: number(&w["dimension_x"]) >= number(&w["dimension_y"]),
        })
        .filter(usable)
        .collect()
}

fn plain(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// `anime` narrows the portraits to characters who appear in it.
pub fn parse_characters(v: &Value, anime: &str) -> Vec<Art> {
    let anime = plain(anime);
    v["data"]["Page"]["characters"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| {
            anime.is_empty()
                || c["media"]["nodes"].as_array().into_iter().flatten().any(|m| {
                    ["romaji", "english"]
                        .iter()
                        .any(|k| plain(&text(&m["title"][k])).contains(&anime))
                })
        })
        .take(4)
        .map(|c| Art {
            url: text(&c["image"]["large"]),
            thumb: text(&c["image"]["large"]),
            page: text(&c["siteUrl"]),
            title: text(&c["name"]["full"]),
            source: "AniList",
            wide: false,
        })
        // AniList uses a placeholder picture when it has none.
        .filter(|a| usable(a) && !a.url.ends_with("default.jpg"))
        .collect()
}

/// A name the way booru tags spell it: `monkey_d._luffy`.
fn tag(name: &str) -> String {
    name.split_whitespace()
        .map(|word| {
            word.chars()
                .filter(|c| c.is_alphanumeric() || ".-_()'!".contains(*c))
                .flat_map(char::to_lowercase)
                .collect::<String>()
        })
        .map(|w| w.trim_start_matches('-').to_string())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join("_")
}

/// Solo pictures first, as they show who is speaking.
pub fn parse_safebooru(v: &Value) -> Vec<Art> {
    let mut posts: Vec<&Value> = v.as_array().into_iter().flatten().collect();
    posts.sort_by_key(|p| !text(&p["tags"]).split(' ').any(|t| t == "solo"));
    posts
        .into_iter()
        // Too small to look good on a full picture.
        .filter(|p| number(&p["width"]).max(number(&p["height"])) >= 800)
        .map(|p| {
            let (w, h) = (number(&p["width"]), number(&p["height"]));
            Art {
                url: text(&p["file_url"]),
                thumb: text(&p["preview_url"]),
                page: format!(
                    "https://safebooru.org/index.php?page=post&s=view&id={}",
                    number(&p["id"])
                ),
                title: format!("Fan art {w}x{h}"),
                source: "Safebooru",
                wide: w >= h,
            }
        })
        .filter(usable)
        .collect()
}

fn anilist(query: &str, variables: Value) -> Result<Value> {
    client()
        .post("https://graphql.anilist.co")
        .send_json(json!({ "query": query, "variables": variables }))
        .map_err(|e| format!("AniList is unreachable: {e}"))?
        .into_json()
        .map_err(|e| format!("AniList sent an unreadable answer: {e}"))
}

/// The names an anime goes by: as typed, then AniList's Japanese and English.
fn titles(anime: &str) -> Vec<String> {
    let mut names = vec![anime.to_string()];
    let q = "query($s:String){Media(search:$s,type:ANIME){title{romaji english}}}";
    if let Ok(v) = anilist(q, json!({ "s": anime })) {
        let title = &v["data"]["Media"]["title"];
        names.extend([text(&title["romaji"]), text(&title["english"])]);
    }
    names.retain(|n| !n.is_empty());
    names
}

/// Booru series tags are mostly the Japanese title, so every title is tried.
fn series_tags(anime: &str) -> Vec<String> {
    let mut tags: Vec<String> = Vec::new();
    for name in titles(anime) {
        // "Naruto: Shippuuden" is tagged under "naruto".
        let short = name.split(':').next().unwrap_or_default();
        for t in [tag(&name), tag(short)] {
            if !t.is_empty() && !tags.contains(&t) {
                tags.push(t);
            }
        }
    }
    tags
}

fn safebooru_search(tags: &str, page: u32) -> Result<Vec<Art>> {
    let body = client()
        .get("https://safebooru.org/index.php")
        .query("page", "dapi")
        .query("s", "post")
        .query("q", "index")
        .query("json", "1")
        .query("limit", "24")
        .query("pid", &page.saturating_sub(1).to_string())
        // Leave out pictures that have words on them.
        .query("tags", &format!("{tags} -english_text -speech_bubble -comic -cover -logo"))
        .call()
        .map_err(|e| format!("Safebooru is unreachable: {e}"))?
        .into_string()
        .map_err(|e| format!("Safebooru sent an unreadable answer: {e}"))?;
    // No match is an empty body.
    if body.trim().is_empty() {
        return Ok(Vec::new());
    }
    serde_json::from_str(&body)
        .map(|v| parse_safebooru(&v))
        .map_err(|e| format!("Safebooru sent an unreadable answer: {e}"))
}

fn safebooru(character: &str, anime: &str, page: u32) -> Result<Vec<Art>> {
    let series = if anime.is_empty() { Vec::new() } else { series_tags(anime) };
    let mut queries = Vec::new();
    if character.is_empty() {
        queries = series;
    } else {
        // Japanese names are tagged family name first, others given name first.
        let words: Vec<&str> = character.split_whitespace().collect();
        let reversed: Vec<&str> = words.iter().rev().copied().collect();
        let mut names = vec![tag(character), tag(&reversed.join(" "))];
        names.dedup();
        for name in names.iter().filter(|n| !n.is_empty()) {
            if series.is_empty() {
                queries.push(format!("{name}*"));
            } else {
                queries.extend(series.iter().map(|s| format!("{name}* {s}")));
            }
        }
    }
    let mut best = Vec::new();
    for query in queries.iter().take(6) {
        let found = safebooru_search(query, page)?;
        if found.len() > best.len() {
            best = found;
        }
        if best.len() >= 8 {
            break;
        }
    }
    Ok(best)
}

fn wallhaven(query: &str, page: u32) -> Result<Vec<Art>> {
    let v: Value = client()
        .get("https://wallhaven.cc/api/v1/search")
        .query("q", query)
        .query("categories", "010") // anime only
        .query("purity", "100") // safe for work only
        .query("sorting", "relevance")
        .query("page", &page.to_string())
        .call()
        .map_err(|e| format!("Wallhaven is unreachable: {e}"))?
        .into_json()
        .map_err(|e| format!("Wallhaven sent an unreadable answer: {e}"))?;
    Ok(parse_wallhaven(&v))
}

/// Pictures without quote text: official portraits from AniList on the first
/// page, then safe-for-work wallpapers from Wallhaven and fan art from
/// Safebooru, taking turns.
pub fn artwork(character: &str, anime: &str, page: u32) -> Result<Vec<Art>> {
    let (character, anime, page) = (character.trim(), anime.trim(), page.max(1));
    if character.is_empty() && anime.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    if page == 1 && !character.is_empty() {
        let q = "query($s:String){Page(perPage:12){characters(search:$s){name{full} image{large} siteUrl media(perPage:6){nodes{title{romaji english}}}}}}";
        if let Ok(v) = anilist(q, json!({ "s": character })) {
            out = parse_characters(&v, anime);
        }
    }
    let both = format!("{character} {anime}");
    let walls = wallhaven(both.trim(), page);
    let fans = safebooru(character, anime, page);
    // One source being down is fine as long as something else answered.
    if out.is_empty() {
        if let (Err(e), Err(_)) = (&walls, &fans) {
            return Err(e.clone());
        }
    }
    let mut walls = walls.unwrap_or_default().into_iter();
    let mut fans = fans.unwrap_or_default().into_iter();
    loop {
        let (w, f) = (walls.next(), fans.next());
        if w.is_none() && f.is_none() {
            break;
        }
        out.extend(w.into_iter().chain(f));
    }
    Ok(out)
}

pub fn download(url: &str) -> Result<Vec<u8>> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("Only http and https addresses work.".into());
    }
    let response = client().get(url).call().map_err(|e| format!("Download failed: {e}"))?;
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Download failed: {e}"))?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_one_quote_or_a_list() {
        let one = json!({"content": " Onward ", "anime": {"name": "A"}, "character": {"name": "B"}});
        assert_eq!(parse_quotes(&json!({ "data": one.clone() }))[0].quote, "Onward");
        assert_eq!(parse_quotes(&json!({ "data": [one, {"content": ""}] })).len(), 1);
        assert!(parse_quotes(&json!({ "status": "error" })).is_empty());
    }

    #[test]
    fn keeps_only_secure_art_links() {
        let v = json!({"data": [
            {"path": "https://w/a.png", "thumbs": {"small": "https://t/a.jpg"}, "url": "https://w/a", "resolution": "10x10"},
            {"path": "file:///x", "thumbs": {"small": "https://t/b.jpg"}},
        ]});
        assert_eq!(parse_wallhaven(&v).len(), 1);
    }

    #[test]
    fn filters_and_merges_quotes() {
        let v = json!([
            {"character": "Levi Ackerman", "show": "Shingeki no Kyojin", "quote": "Think."},
            {"character": "Levi Kazama", "show": "Other", "quote": "No."},
        ]);
        let titles = ["Attack on Titan".to_string(), "Shingeki no Kyojin".to_string()];
        let mut list = parse_yurippe(&v, "levi", &titles);
        assert_eq!(list.len(), 1);
        let again = parse_yurippe(&v, "levi", &[]);
        merge(&mut list, again);
        assert_eq!(list.len(), 2);
    }

    #[test]
    fn spells_booru_tags_and_puts_solo_first() {
        assert_eq!(tag(" Monkey D. Luffy "), "monkey_d._luffy");
        assert_eq!(tag("-rating:* Levi"), "rating_levi");
        let post = |id: u32, tags: &str| json!({"id": id, "tags": tags, "width": 2000, "height": "1000", "file_url": "https://s/f", "preview_url": "https://s/p"});
        let art = parse_safebooru(&json!([post(1, "a group"), post(2, "a solo")]));
        assert!(art[0].page.ends_with("=2") && art[0].wide);
    }

    #[test]
    fn narrows_portraits_to_the_anime() {
        let c = |name: &str, title: &str| json!({"name": {"full": name}, "image": {"large": "https://a/p.png"}, "siteUrl": "u", "media": {"nodes": [{"title": {"romaji": title, "english": null}}]}});
        let v = json!({"data": {"Page": {"characters": [c("One", "Fairy Tail"), c("Two", "Naruto")]}}});
        assert_eq!(parse_characters(&v, "fairy tail")[0].title, "One");
        assert_eq!(parse_characters(&v, "").len(), 2);
    }

    #[test]
    #[ignore]
    fn live_services() {
        let hits = quotes("Monkey D. Luffy", "One Piece", 1).unwrap();
        assert!(!hits.quotes.is_empty() && hits.quotes.iter().all(|q| q.character.contains("Luffy")));
        let makarov = quotes("Makarov", "Fairy Tail", 1).unwrap().quotes;
        assert!(makarov.iter().any(|q| q.source == YURIPPE) && makarov.len() > 5, "Yurippe");
        let levi = quotes("Levi", "Attack on Titan", 1).unwrap().quotes;
        assert!(levi.iter().any(|q| q.source == YURIPPE), "Japanese title");
        assert!(quotes("Makarov", "Naruto", 1).unwrap().quotes.is_empty(), "both filters apply");
        let art = artwork("Monkey D. Luffy", "One Piece", 1).unwrap();
        assert!(art.iter().any(|a| a.source == "Safebooru"), "Safebooru");
        let levi = artwork("Levi", "Attack on Titan", 1).unwrap();
        assert!(levi.iter().any(|a| a.source == "Safebooru"), "romaji series tag");
        assert!(art.iter().any(|a| a.source == "Wallhaven"), "Wallhaven");
        assert!(art.iter().any(|a| a.source == "AniList"), "AniList characters");
    }
}
