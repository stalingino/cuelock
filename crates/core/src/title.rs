//! Parses what a person types: "Severance S2E3", "dark 1x04", "Inception 2010".

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Episode {
    pub season: u32,
    pub number: u32,
}

impl std::fmt::Display for Episode {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "S{:02}E{:02}", self.season, self.number)
    }
}

/// Find the episode someone means in a show's ordered episode list.
///
/// Long-running shows are often numbered straight through: Bleach "S01E115"
/// is the 115th episode, listed as S06E06.
pub fn resolve(list: &[Episode], wanted: Episode) -> Option<Episode> {
    if list.contains(&wanted) {
        return Some(wanted);
    }
    let last = list
        .iter()
        .filter(|e| e.season == wanted.season)
        .map(|e| e.number)
        .max()?;
    if wanted.number <= last {
        return None;
    }
    list.get(wanted.number as usize - 1).copied()
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Query {
    pub title: String,
    pub year: Option<u32>,
    pub season: Option<u32>,
    pub episode: Option<u32>,
}

fn number_after(s: &str, prefix: &[&str]) -> Option<u32> {
    prefix
        .iter()
        .find_map(|p| s.strip_prefix(p))
        .and_then(|r| r.parse().ok())
}

fn season_episode(w: &str) -> Option<(u32, Option<u32>)> {
    if let Some((s, e)) = w.split_once('x') {
        if let (Ok(s), Ok(e)) = (s.parse(), e.parse()) {
            return (s < 100).then_some((s, Some(e)));
        }
    }
    let r = w.strip_prefix('s')?;
    match r.split_once('e') {
        Some((s, e)) => Some((s.parse().ok()?, Some(e.parse().ok()?))),
        None => Some((r.parse().ok()?, None)),
    }
}

impl Query {
    pub fn parse(input: &str) -> Query {
        let mut q = Query::default();
        let mut title: Vec<&str> = Vec::new();
        let toks: Vec<&str> = input
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter(|t| !t.is_empty())
            .collect();
        let mut i = 0;
        while i < toks.len() {
            let w = toks[i].to_lowercase();
            let next = toks.get(i + 1).and_then(|n| n.parse::<u32>().ok());
            // Never consume the first word: it is always part of the title.
            if i > 0 {
                if let Some((s, e)) = season_episode(&w) {
                    q.season = Some(s);
                    q.episode = e.or(q.episode);
                    i += 1;
                    continue;
                }
                if w == "season" && next.is_some() {
                    q.season = next;
                    i += 2;
                    continue;
                }
                if matches!(w.as_str(), "episode" | "ep") && next.is_some() {
                    q.episode = next;
                    i += 2;
                    continue;
                }
                if let (Some(_), Some(e)) = (q.season, number_after(&w, &["ep", "e"])) {
                    q.episode = Some(e);
                    i += 1;
                    continue;
                }
                let y = w.trim_matches(['(', ')']);
                if let (4, Ok(y @ 1900..=2099)) = (y.len(), y.parse::<u32>()) {
                    q.year = Some(y);
                    i += 1;
                    continue;
                }
            }
            title.push(toks[i]);
            i += 1;
        }
        if q.episode.is_some() && q.season.is_none() {
            q.season = Some(1);
        }
        q.title = title.join(" ");
        q
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> (String, Option<u32>, Option<u32>, Option<u32>) {
        let q = Query::parse(s);
        (q.title, q.year, q.season, q.episode)
    }

    #[test]
    fn counts_straight_through_when_the_season_is_too_short() {
        let list: Vec<Episode> = [(1, 20), (2, 21), (3, 22), (4, 28), (5, 18), (6, 22)]
            .iter()
            .flat_map(|&(season, n)| (1..=n).map(move |number| Episode { season, number }))
            .collect();
        let at = |season, number| resolve(&list, Episode { season, number }).map(|e| (e.season, e.number));
        assert_eq!(at(1, 115), Some((6, 6)));
        assert_eq!(at(1, 20), Some((1, 20)));
        assert_eq!(at(6, 6), Some((6, 6)));
        assert_eq!(at(1, 500), None);
        assert_eq!(at(9, 1), None);
    }

    #[test]
    fn understands_common_forms() {
        assert_eq!(p("Severance S2E3"), ("Severance".into(), None, Some(2), Some(3)));
        assert_eq!(p("dark 1x04"), ("dark".into(), None, Some(1), Some(4)));
        assert_eq!(
            p("The Bear season 2 episode 7"),
            ("The Bear".into(), None, Some(2), Some(7))
        );
        assert_eq!(p("The Bear s02 e07"), ("The Bear".into(), None, Some(2), Some(7)));
        assert_eq!(p("Inception (2010)"), ("Inception".into(), Some(2010), None, None));
        assert_eq!(p("1917"), ("1917".into(), None, None, None));
        assert_eq!(p("Severance"), ("Severance".into(), None, None, None));
    }
}
