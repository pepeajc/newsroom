//! Deterministic checks of final scores in Spanish fact and draft sentences (ADR 038): the winner's points come
//! first after a winning word, and a result between two KB teams must agree with the stored box score of that game.
//! Anything doubtful (one team, several games, a partial score, another date) is not judged.

use crate::dedup::strip_accents;
use crate::fetcher::schedule::Game;
use crate::kb::{Kind, Tagger};
use jiff::{ToSpan, civil::Date};
use std::ops::Range;

/// Below this a pair of numbers may be a season record ("14-20") or a set score, whose order means something else.
const MIN_POINTS: u32 = 50;
/// How many days before the sheet's date a game between the two teams is taken for the one in the text.
const WINDOW_DAYS: i64 = 3;

const WIN_VERBS: [&str; 10] = [
    "vencieron",
    "vencio",
    "ganaron",
    "gano",
    "derrotaron",
    "derroto",
    "superaron",
    "supero",
    "impusieron",
    "impuso",
];
const WIN_NOUNS: [&str; 3] = ["victoria", "triunfo", "favor"];
const LOSS_STEMS: [&str; 3] = ["perd", "cay", "caid"];
/// The score next to one of these may not be the final one.
const PARTIAL: [&str; 10] = [
    "descanso",
    "mitad",
    "cuarto",
    "cuartos",
    "periodo",
    "parcial",
    "remontar",
    "remontando",
    "remontaron",
    "ventaja",
];
const MONTHS: [&str; 12] = [
    "enero",
    "febrero",
    "marzo",
    "abril",
    "mayo",
    "junio",
    "julio",
    "agosto",
    "septiembre",
    "octubre",
    "noviembre",
    "diciembre",
];

/// A finished game of a stored box score, with the teams as KB cards.
#[derive(Debug, Clone, PartialEq)]
pub struct Final {
    /// The league's game day.
    day: Date,
    /// Winner first.
    teams: [usize; 2],
    points: [u32; 2],
}

/// The stored games (`articles.game_json`) that are final and whose two teams have a KB card.
pub fn finals(games: &[String], tagger: &Tagger) -> Vec<Final> {
    // The feed's name may be an alias of the card ("LA Clippers").
    let card = |name: &str, day: Date| {
        let found = tagger.index.scan(&tagger.kb, name, day).mentions;
        let mut teams = found
            .iter()
            .map(|m| m.card)
            .filter(|&c| tagger.kb.cards[c].kind == Kind::Team);
        match (teams.next(), teams.next()) {
            (Some(c), None) => Some(c),
            _ => None,
        }
    };
    games
        .iter()
        .filter_map(|j| serde_json::from_str::<Game>(j).ok())
        .filter(|g| g.status == "final")
        .filter_map(|g| {
            let day: Date = g.date.parse().ok()?;
            let (h, a) = (
                (card(&g.home.name, day)?, g.home.score?),
                (card(&g.away.name, day)?, g.away.score?),
            );
            let (w, l) = if h.1 > a.1 { (h, a) } else { (a, h) };
            Some(Final {
                day,
                teams: [w.0, l.0],
                points: [w.1, l.1],
            })
        })
        .collect()
}

struct Pair {
    first: Range<usize>,
    second: Range<usize>,
    points: [u32; 2],
}

/// The "118-85" pairs of a text (hyphen or dash), both numbers of 1–3 digits; dates and longer chains are not pairs.
fn pairs(text: &str) -> Vec<Pair> {
    let is_dash = |c: char| matches!(c, '-' | '–' | '—');
    // Maximal runs of digits, with the text between each and the next.
    let mut runs: Vec<Range<usize>> = vec![];
    for (i, c) in text.char_indices() {
        if c.is_ascii_digit() {
            match runs.last_mut() {
                Some(r) if r.end == i => r.end = i + 1,
                _ => runs.push(i..i + 1),
            }
        }
    }
    let joined = |a: &Range<usize>, b: &Range<usize>| {
        let mut gap = text[a.end..b.start].trim().chars();
        gap.next().is_some_and(is_dash) && gap.next().is_none()
    };
    (0..runs.len().saturating_sub(1))
        .filter(|&i| joined(&runs[i], &runs[i + 1]))
        .filter(|&i| i == 0 || !joined(&runs[i - 1], &runs[i]))
        .filter(|&i| i + 2 >= runs.len() || !joined(&runs[i + 1], &runs[i + 2]))
        .filter(|&i| runs[i].len() <= 3 && runs[i + 1].len() <= 3)
        .filter_map(|i| {
            let (first, second) = (runs[i].clone(), runs[i + 1].clone());
            let points = [
                text[first.clone()].parse().ok()?,
                text[second.clone()].parse().ok()?,
            ];
            Some(Pair {
                first,
                second,
                points,
            })
        })
        .collect()
}

fn tokens(text: &str) -> Vec<String> {
    strip_accents(text)
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(String::from)
        .collect()
}

fn has(words: &[String], list: &[&str]) -> bool {
    words.iter().any(|w| list.contains(&w.as_str()))
}

fn is_loss(words: &[String]) -> bool {
    words
        .iter()
        .any(|w| w == "derrota" || LOSS_STEMS.iter().any(|s| w.starts_with(s)))
}

/// "vencieron 111-120" → "vencieron 120-111": after a winning word the winner's points, the higher ones, go first.
/// Sources write some scores home team first. `None` when there is nothing to fix or the sentence is not clear.
pub fn winner_first(text: &str) -> Option<String> {
    let words = tokens(text);
    if !(has(&words, &WIN_VERBS) || has(&words, &WIN_NOUNS))
        || is_loss(&words)
        || has(&words, &PARTIAL)
    {
        return None;
    }
    let all = pairs(text);
    let mut scores = all
        .iter()
        .filter(|p| p.points.iter().all(|&n| n >= MIN_POINTS));
    let (p, None) = (scores.next()?, scores.next()) else {
        return None;
    };
    (p.points[0] < p.points[1]).then(|| {
        format!(
            "{}{}{}{}{}",
            &text[..p.first.start],
            &text[p.second.clone()],
            &text[p.first.end..p.second.start],
            &text[p.first.clone()],
            &text[p.second.end..]
        )
    })
}

/// The day a text names ("el 25 de noviembre"), in the year that puts it closest before `day`.
fn stated_day(words: &[String], day: Date) -> Option<Date> {
    words.windows(3).find_map(|w| {
        let month = MONTHS.iter().position(|m| *m == w[2])? + 1;
        let d: i8 = (w[1] == "de").then(|| w[0].parse().ok())??;
        let at = |year| Date::new(year, month as i8, d).ok();
        at(day.year())
            .filter(|x| *x <= day.saturating_add(WINDOW_DAYS.days()))
            .or_else(|| at(day.year() - 1))
    })
}

/// Why `text` contradicts the stored box score of the game it tells, if it does. Judged only when it names exactly
/// two KB teams, has a result word and one single stored game between them fits the date (`day` = the sheet's).
pub fn contradiction(text: &str, day: Date, finals: &[Final], tagger: &Tagger) -> Option<String> {
    let words = tokens(text);
    let win_verb = has(&words, &WIN_VERBS);
    let loss = is_loss(&words);
    if !(win_verb || loss || has(&words, &WIN_NOUNS)) || has(&words, &PARTIAL) {
        return None;
    }
    let plain = strip_accents(text);
    // (position of the first mention, card) of each team, in text order.
    let mut teams: Vec<(usize, usize)> = tagger
        .index
        .scan(&tagger.kb, text, day)
        .mentions
        .iter()
        .filter(|m| tagger.kb.cards[m.card].kind == Kind::Team)
        .map(|m| {
            let at = m.terms.iter().filter_map(|t| plain.find(t.as_str())).min();
            (at.unwrap_or(0), m.card)
        })
        .collect();
    teams.sort_unstable();
    let [(from, first), (to, second)] = teams[..] else {
        return None;
    };
    let (earliest, latest) = match stated_day(&words, day) {
        // A game of the night before is still told with the reader's date.
        Some(d) => (d.saturating_sub(1.day()), d),
        None => (day.saturating_sub(WINDOW_DAYS.days()), day),
    };
    let mut games = finals.iter().filter(|g| {
        (earliest..=latest).contains(&g.day)
            && g.teams.contains(&first)
            && g.teams.contains(&second)
    });
    let (game, None) = (games.next()?, games.next()) else {
        return None;
    };
    let [win, lose] = game.points;
    let name = |c: usize| tagger.kb.cards[c].name.as_str();
    let official = format!(
        "the box score says {} {win}, {} {lose}",
        name(game.teams[0]),
        name(game.teams[1])
    );
    // A record or a half-time score is far below the final one.
    let scores: Vec<[u32; 2]> = pairs(text)
        .iter()
        .map(|p| p.points)
        .filter(|p| p.iter().all(|&n| n * 3 >= lose * 2))
        .collect();
    if let [p] = scores[..]
        && p != [win, lose]
        && p != [lose, win]
    {
        return Some(format!("{}-{}, but {official}", p[0], p[1]));
    }
    // "A vencieron a B": A is the winner. Only with the verb between both names.
    let between = plain.get(from..to).map(tokens).unwrap_or_default();
    if !scores.is_empty() && !loss && has(&between, &WIN_VERBS) && first != game.teams[0] {
        return Some(format!("winner {}, but {official}", name(first)));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kb::{Card, Kb, parse_card};
    use std::collections::BTreeMap;

    fn card(id: &str, kind: &str, name: &str, extra: &str) -> Card {
        let text = format!(
            "+++\nid = \"{id}\"\nkind = \"{kind}\"\nname = \"{name}\"\nupdated = 2026-12-08\n{extra}+++\n"
        );
        parse_card(&text, std::path::Path::new("c.md")).unwrap()
    }

    fn day(s: &str) -> Date {
        s.parse().unwrap()
    }

    #[test]
    fn the_winner_s_points_go_first() {
        let fixed = |t: &str| winner_first(t);
        assert_eq!(
            fixed("Los Nuggets vencieron 111-120 a los Blazers.").as_deref(),
            Some("Los Nuggets vencieron 120-111 a los Blazers.")
        );
        assert_eq!(
            fixed("El marcador fue 111–117 a favor de los Mavericks.").as_deref(),
            Some("El marcador fue 117–111 a favor de los Mavericks.")
        );
        for untouched in [
            "Los Nuggets vencieron 120-111 a los Blazers.",
            "Los Nuggets perdieron 111-120 contra los Blazers.",
            "Tras la victoria, los Pistons quedan 14-20.",
            "Los Nuggets vencieron tras ir 55-61 al descanso.",
            "Los Nuggets ganaron el partido del 2026-12-30.",
            "Ganaron 101-120 y 99-104.",
        ] {
            assert_eq!(fixed(untouched), None, "{untouched}");
        }
    }

    #[test]
    fn a_result_must_agree_with_the_box_score() {
        let nick = |n: &str| format!("nicknames = [\"{n}\"]\n");
        let cards = vec![
            card("phi", "team", "Philadelphia 76ers", &nick("Sixers")),
            card("sac", "team", "Sacramento Kings", ""),
            card("lal", "team", "Los Angeles Lakers", &nick("Lakers")),
        ];
        let tagger = Tagger::new(Kb::from_cards(cards, BTreeMap::new())).unwrap();
        let game = |date: &str, status: &str, home: u32, away: u32| {
            format!(
                r#"{{"espn_game_id":"1","date":"{date}","start_time_utc":"x","arena":null,"city":null,
                "status":"{status}","home":{{"name":"Sacramento Kings","abbr":null,"score":{home}}},
                "away":{{"name":"Philadelphia 76ers","abbr":null,"score":{away}}}}}"#
            )
        };
        let one = finals(
            &[
                game("2026-12-29", "final", 85, 128),
                game("2026-12-30", "scheduled", 0, 0),
            ],
            &tagger,
        );
        assert_eq!(one.len(), 1);
        let check = |t: &str, d: &str| contradiction(t, day(d), &one, &tagger);

        // Story 1067: the source printed a wrong score.
        let wrong = "Los Philadelphia 76ers vencieron a los Sacramento Kings por 118-85.";
        assert_eq!(
            check(wrong, "2026-12-30").unwrap(),
            "118-85, but the box score says Philadelphia 76ers 128, Sacramento Kings 85"
        );
        assert!(
            check(
                "Los Sacramento Kings vencieron a los Sixers 128-85.",
                "2026-12-29"
            )
            .unwrap()
            .starts_with("winner Sacramento Kings")
        );
        let agrees = [
            "Los Sixers vencieron a los Sacramento Kings por 128-85.",
            "Los Sixers vencieron a los Sacramento Kings por 85–128.",
            "Los Sacramento Kings perdieron 128-85 contra los Sixers.",
            // Not the final score, another date, one team, three teams, no result.
            "Los Sixers (18-14) vencieron a los Sacramento Kings.",
            "Los Sixers ganaban 61-40 a los Sacramento Kings al descanso.",
            "Los Sixers vencieron a los Sacramento Kings por 111-104 el 25 de noviembre.",
            "Los Sixers ganaron 118-85.",
            "Los Sixers vencieron 118-85 a los Sacramento Kings y a los Lakers.",
            "Los Sixers juegan contra los Sacramento Kings: 118-85.",
        ];
        for t in agrees {
            assert_eq!(check(t, "2026-12-30"), None, "{t}");
        }
        assert!(
            check(
                &format!("El 30 de diciembre de 2026, {wrong}"),
                "2026-12-30"
            )
            .is_some()
        );
        assert_eq!(check(wrong, "2027-01-10"), None, "the game is too old");
        // Two games between the teams in the window: no telling which one.
        let two = finals(
            &[
                game("2026-12-29", "final", 85, 128),
                game("2026-12-28", "final", 90, 99),
            ],
            &tagger,
        );
        assert_eq!(contradiction(wrong, day("2026-12-30"), &two, &tagger), None);
    }
}
