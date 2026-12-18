//! Normalisation and dedup (pipeline step 2, docs/PLAN.md §1, ADR 007).
//! - `normalize_url`: the key that makes the same article fetched twice a no-op.
//! - `similar_titles`: groups the same story across sources by title tokens.
//! - `same_event`: second tier, groups by shared KB entities, also across languages (ADR 013).

use std::collections::HashSet;
use unicode_normalization::UnicodeNormalization;
use url::Url;

/// Query parameters that only track the click, never select content.
const TRACKING_PARAMS: &[&str] = &["fbclid", "gclid", "mc_cid", "mc_eid", "cmpid", "ref"];

/// Canonical form of an article URL: no scheme, no `www.`, lowercase host, no fragment,
/// no tracking parameters (`utm_*` and `TRACKING_PARAMS`), no trailing `/`.
/// Two URLs with the same key are the same article. Unparseable input is returned trimmed.
pub fn normalize_url(raw: &str) -> String {
    let Ok(url) = Url::parse(raw.trim()) else {
        return raw.trim().to_string();
    };
    let host = url.host_str().unwrap_or_default().to_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    let port = url.port().map(|p| format!(":{p}")).unwrap_or_default();
    let path = url.path().trim_end_matches('/');
    let query: Vec<String> = url
        .query_pairs()
        .filter(|(k, _)| {
            let k = k.to_lowercase();
            !k.starts_with("utm_") && !TRACKING_PARAMS.contains(&k.as_str())
        })
        .map(|(k, v)| {
            if v.is_empty() {
                k.into_owned()
            } else {
                format!("{k}={v}")
            }
        })
        .collect();
    let query = if query.is_empty() {
        String::new()
    } else {
        format!("?{}", query.join("&"))
    };
    format!("{host}{port}{path}{query}")
}

/// Accents removed, case kept (NFD minus combining marks): "Dončić" → "Doncic".
pub fn strip_accents(s: &str) -> String {
    s.nfd()
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .collect()
}

/// Lowercase with accents removed: "Dončić" → "doncic".
pub fn fold(s: &str) -> String {
    strip_accents(s).to_lowercase()
}

/// Function words (en/es) that would otherwise make unrelated titles look alike.
/// Language-generic, not area-specific.
const STOPWORDS: &[&str] = &[
    // en
    "about", "after", "again", "against", "also", "back", "been", "before", "being", "could",
    "does", "down", "during", "from", "have", "here", "into", "just", "more", "most", "much",
    "only", "over", "says", "than", "that", "their", "them", "then", "there", "these", "they",
    "this", "what", "when", "where", "which", "while", "will", "with", "without", "would", "your",
    // es
    "ante", "como", "contra", "desde", "donde", "durante", "entre", "esta", "este", "esto", "hace",
    "hasta", "para", "pero", "porque", "según", "segun", "sido", "sobre", "también", "tambien",
    "tiene", "todo", "tras", "una", "unos", "unas", "ya",
];

/// Content tokens of a title: lowercase, accents removed, split on non-alphanumerics; words of
/// 4+ letters that are not stopwords, plus every number (scores and stats are strong signals)
/// except years (1900–2099), which every season-related title shares.
pub fn title_tokens(title: &str) -> HashSet<String> {
    fold(title)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| {
            let numeric = !w.is_empty() && w.chars().all(|c| c.is_ascii_digit());
            let year = numeric && w.len() == 4 && (w.starts_with("19") || w.starts_with("20"));
            if numeric {
                !year
            } else {
                w.chars().count() >= 4 && !STOPWORDS.contains(w)
            }
        })
        .map(str::to_string)
        .collect()
}

/// Minimum shared content tokens for two titles to be the same story.
pub const MIN_SHARED: usize = 3;
/// Minimum share of the *shorter* title's tokens that must appear in the other one.
pub const MIN_OVERLAP: f64 = 0.5;

/// Same story? Deliberately conservative: a missed merge costs a duplicate candidate for the
/// editor, a wrong merge hides a story.
pub fn similar_titles(a: &HashSet<String>, b: &HashSet<String>) -> bool {
    let shared = a.intersection(b).count();
    let smaller = a.len().min(b.len());
    smaller > 0 && shared >= MIN_SHARED && shared as f64 / smaller as f64 >= MIN_OVERLAP
}

/// KB entities found in a title (card indexes), teams also listed apart.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Entities {
    pub all: HashSet<usize>,
    pub teams: HashSet<usize>,
}

/// Same event by KB entities (ADR 013), only tried when no title matches by tokens:
/// ≥ 2 shared teams (two teams in the news within a day ≈ their game) or ≥ 3 shared entities.
/// One player and his team is never enough: it matches every piece about that player.
/// Returns the number of shared entities, the strength of the match.
pub fn same_event(a: &Entities, b: &Entities) -> Option<usize> {
    let teams = a.teams.intersection(&b.teams).count();
    let shared = a.all.intersection(&b.all).count();
    (teams >= 2 || shared >= 3).then_some(shared)
}

/// Same single-subject event among items of the *same category* judged the same day (daily selection guard,
/// ADR 029): ≥ 2 shared entities and at least one of them not a team ("Kawhi" + "Raptors" in two injury
/// reports). A team pair alone is the game case, already covered by [`same_event`].
pub fn same_subject_event(a: &Entities, b: &Entities) -> bool {
    let shared = a.all.intersection(&b.all).count();
    let teams = a.teams.intersection(&b.teams).count();
    shared >= 2 && shared > teams
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_normalise_to_the_same_key() {
        let key = "si.com/nba/kings/story";
        for raw in [
            "https://www.si.com/nba/kings/story?utm_source=RSS",
            "http://si.com/nba/kings/story/",
            "https://WWW.SI.COM/nba/kings/story#comments",
            "https://si.com/nba/kings/story?utm_medium=x&fbclid=abc",
        ] {
            assert_eq!(normalize_url(raw), key, "{raw}");
        }
    }

    #[test]
    fn content_query_parameters_are_kept() {
        assert_eq!(
            normalize_url("https://news.example/story?id=42&utm_source=rss"),
            "news.example/story?id=42"
        );
        // Path case is significant on most servers.
        assert_ne!(
            normalize_url("https://news.example/Story"),
            normalize_url("https://news.example/story")
        );
    }

    #[test]
    fn tokens_fold_accents_and_drop_function_words() {
        let t = title_tokens("Los Ángeles: Dončić anota 41 puntos tras la victoria");
        for w in ["angeles", "doncic", "anota", "41", "puntos", "victoria"] {
            assert!(t.contains(w), "{w} missing in {t:?}");
        }
        assert!(!t.contains("tras") && !t.contains("los") && !t.contains("la"));
    }

    fn same(a: &str, b: &str) -> bool {
        similar_titles(&title_tokens(a), &title_tokens(b))
    }

    #[test]
    fn same_story_across_outlets_is_grouped() {
        assert!(same(
            "Kings fire Doug Christie after 2-19 start",
            "Source: Kings Fire Doug Christie After 2–19 Start to Season"
        ));
        assert!(same(
            "Los Kings, el peor equipo de la NBA, despiden al entrenador Doug Christie",
            "Kings despiden a Christie tras inicio de 2-19"
        ));
        // Player names carry across languages.
        assert!(same(
            "Doncic destroza a los Pelicans con un triple-doble de 45 puntos",
            "\"Es un talento único\": Luka Doncic hace historia con triple-doble de 45 puntos"
        ));
    }

    #[test]
    fn different_stories_about_the_same_teams_are_not_grouped() {
        assert!(!same(
            "Lakers vs. Thunder preview: injury report",
            "Lakers beat Thunder 112-104 behind LeBron James"
        ));
        assert!(!same(
            "Studs and Duds from Wizards Bounce Back Win over the Knicks",
            "3 Things Knicks' Box Score vs. Wizards Won't Tell You"
        ));
        // Years are not a signal: every season piece shares them.
        assert!(!same(
            "NBA: Todos los acuerdos de la temporada 2026-27",
            "NBA: Las siete grandes sorpresas de la temporada 2026-27"
        ));
    }

    fn ents(all: &[usize], teams: &[usize]) -> Entities {
        Entities {
            all: all.iter().chain(teams).copied().collect(),
            teams: teams.iter().copied().collect(),
        }
    }

    #[test]
    fn same_event_needs_two_teams_or_three_entities() {
        // Two teams (1, 2) ≈ their game, whatever the language of the titles.
        assert_eq!(
            same_event(&ents(&[], &[1, 2]), &ents(&[7], &[1, 2])),
            Some(2)
        );
        // A player (7) and his team (1): every piece about him shares that.
        assert_eq!(same_event(&ents(&[7], &[1]), &ents(&[7], &[1, 3])), None);
        // Three shared entities, one team.
        assert_eq!(
            same_event(&ents(&[7, 8], &[1]), &ents(&[7, 8], &[1])),
            Some(3)
        );
        assert_eq!(same_event(&Entities::default(), &Entities::default()), None);
    }

    #[test]
    fn subject_event_needs_a_shared_person_and_two_entities() {
        let ents = |all: &[usize], teams: &[usize]| Entities {
            all: all.iter().copied().collect(),
            teams: teams.iter().copied().collect(),
        };
        // player 1 + team 10 in both: same event.
        assert!(same_subject_event(
            &ents(&[1, 10], &[10]),
            &ents(&[1, 10, 11], &[10, 11])
        ));
        // only the team shared, or only one entity: not enough.
        assert!(!same_subject_event(
            &ents(&[1, 10], &[10]),
            &ents(&[2, 10], &[10])
        ));
        assert!(!same_subject_event(
            &ents(&[1], &[]),
            &ents(&[1, 10], &[10])
        ));
        // two teams and nobody else is the game rule, not this one.
        assert!(!same_subject_event(
            &ents(&[10, 11], &[10, 11]),
            &ents(&[10, 11], &[10, 11])
        ));
    }
}
