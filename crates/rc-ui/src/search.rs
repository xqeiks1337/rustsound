use rc_core::{SearchResults, SoundCloudApi, Track};
use std::collections::HashSet;
use std::sync::Arc;

const LATIN_KEYS: &str = "`qwertyuiop[]asdfghjkl;'zxcvbnm,.";
const CYRILLIC_KEYS: &str = "ёйцукенгшщзхъфывапролджэячсмитьбю";

fn normalize(text: &str) -> String {
    text.to_lowercase().replace('ё', "е")
}

fn alternate_queries(query: &str) -> Vec<String> {
    let lower = query.to_lowercase();
    let latin_count = lower.chars().filter(char::is_ascii_alphabetic).count();
    let cyrillic_count = lower.chars().filter(|c| ('а'..='я').contains(c) || *c == 'ё').count();
    if latin_count.max(cyrillic_count) < 3 || (latin_count > 0 && cyrillic_count > 0) {
        return Vec::new();
    }

    let (from, to) = if latin_count > 0 {
        (LATIN_KEYS, CYRILLIC_KEYS)
    } else {
        (CYRILLIC_KEYS, LATIN_KEYS)
    };
    let layout = lower.chars().map(|ch| {
        from.chars().zip(to.chars())
            .find_map(|(a, b)| (ch == a).then_some(b))
            .unwrap_or(ch)
    }).collect();
    let mut variants = vec![layout];
    if cyrillic_count > 0 {
        let mut transliterated = String::new();
        for ch in lower.chars() {
            if let Some((_, replacement)) = [
                ('а',"a"), ('б',"b"), ('в',"v"), ('г',"g"), ('д',"d"), ('е',"e"), ('ё',"yo"),
                ('ж',"zh"), ('з',"z"), ('и',"i"), ('й',"y"), ('к',"k"), ('л',"l"), ('м',"m"),
                ('н',"n"), ('о',"o"), ('п',"p"), ('р',"r"), ('с',"s"), ('т',"t"), ('у',"u"),
                ('ф',"f"), ('х',"kh"), ('ц',"ts"), ('ч',"ch"), ('ш',"sh"), ('щ',"shch"),
                ('ъ',""), ('ы',"y"), ('ь',""), ('э',"e"), ('ю',"yu"), ('я',"ya"),
            ].iter().find(|(letter, _)| *letter == ch) {
                transliterated.push_str(replacement);
            } else {
                transliterated.push(ch);
            }
        }
        if !transliterated.is_empty() && !variants.contains(&transliterated) {
            variants.push(transliterated);
        }
    } else {
        const DIGRAPHS: [(&str, &str); 10] = [
            ("shch", "щ"), ("yo", "ё"), ("zh", "ж"), ("kh", "х"), ("ts", "ц"),
            ("ch", "ч"), ("sh", "ш"), ("yu", "ю"), ("ya", "я"), ("ye", "е"),
        ];
        let mut tail = lower.as_str();
        let mut transliterated = String::new();
        while let Some(ch) = tail.chars().next() {
            if let Some((prefix, result)) = DIGRAPHS.iter().find(|(prefix, _)| tail.starts_with(prefix)) {
                transliterated.push_str(result);
                tail = &tail[prefix.len()..];
                continue;
            }
            transliterated.push(
                "abcdefghijklmnopqrstuvwxyz".chars().zip("абкдефгхийклмнопкрстуввхыз".chars())
                    .find_map(|(key, value)| (key == ch).then_some(value)).unwrap_or(ch),
            );
            tail = &tail[ch.len_utf8()..];
        }
        if !variants.contains(&transliterated) {
            variants.push(transliterated);
        }
    }
    variants
}

fn differs_by_one_edit(left: &str, right: &str) -> bool {
    let (short, long) = if left.chars().count() > right.chars().count() {
        (right, left)
    } else {
        (left, right)
    };
    let extra = long.chars().count() - short.chars().count();
    if extra > 1 {
        return false;
    }
    let mut long = long.chars().peekable();
    let mut changed = false;
    for ch in short.chars() {
        if long.next() == Some(ch) {
            continue;
        }
        if changed || (extra == 1 && long.next() != Some(ch)) {
            return false;
        }
        changed = true;
    }
    long.next().is_none() || (!changed && extra == 1)
}

pub(crate) struct TrackQuery {
    original: String,
    variants: Vec<String>,
}

impl TrackQuery {
    pub(crate) fn new(query: &str) -> Self {
        Self {
            original: normalize(query),
            variants: alternate_queries(query).into_iter().map(|q| normalize(&q)).collect(),
        }
    }

    pub(crate) fn score(&self, track: &Track) -> u8 {
        if self.original.is_empty() {
            return 3;
        }
        let title = normalize(&track.title);
        let artist = normalize(track.user.display_name());
        let genre = track.genre.as_deref().map(normalize);
        let fields = [title.as_str(), &artist, genre.as_deref().unwrap_or("")];
        if fields.iter().any(|field| field.contains(&self.original)) {
            return 3;
        }
        if self.variants.iter().any(|query| fields.iter().any(|field| field.contains(query))) {
            return 2;
        }
        if !self.original.contains(char::is_whitespace)
            && self.original.chars().count() >= 4
            && fields.iter().flat_map(|field| field.split(|c: char| !c.is_alphanumeric()))
                .any(|token| !token.is_empty() && differs_by_one_edit(&self.original, token))
        {
            return 1;
        }
        0
    }
}

pub(crate) fn library_matches(
    query: &str,
    sources: [Arc<Vec<Track>>; 2],
    limit: usize,
) -> Vec<Track> {
    let query = TrackQuery::new(query);
    let mut seen = HashSet::new();
    let mut ranked = [Vec::new(), Vec::new(), Vec::new()];
    for track in sources.iter().flat_map(|tracks| tracks.iter()) {
        let score = query.score(track);
        if score == 0 {
            continue;
        }
        let bucket = &mut ranked[usize::from(3 - score)];
        if bucket.len() < limit && seen.insert(track.id) {
            bucket.push(track);
        }
        if ranked[0].len() == limit {
            break;
        }
    }
    ranked.into_iter().flatten().take(limit).cloned().collect()
}

pub(crate) async fn search_cloud(
    api: &SoundCloudApi,
    query: &str,
    preview: bool,
) -> anyhow::Result<SearchResults> {
    let limit = if preview { 7 } else { 30 };
    let mut results = if preview {
        let (tr_res, pl_res) = tokio::join!(
            api.search_tracks(query, limit),
            api.search_playlists(query, 5),
        );
        SearchResults {
            query: query.to_owned(),
            tracks: tr_res?,
            playlists: pl_res.unwrap_or_default(),
            ..Default::default()
        }
    } else {
        api.search(query, limit).await?
    };
    if results.tracks.is_empty() {
        for alternate in alternate_queries(query) {
            if let Ok(tracks) = api.search_tracks(&alternate, limit).await
                && !tracks.is_empty()
            {
                results.tracks = tracks;
                break;
            }
        }
    }
    if results.playlists.is_empty() {
        let pl_limit = if preview { 5 } else { 12 };
        for alternate in alternate_queries(query) {
            if let Ok(playlists) = api.search_playlists(&alternate, pl_limit).await
                && !playlists.is_empty()
            {
                results.playlists = playlists;
                break;
            }
        }
    }
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_scores_exact_layout_transliteration_and_typo_matches() {
        let hello = Track { title: "Hello".into(), ..Default::default() };
        let platina = Track { title: "Платина".into(), ..Default::default() };
        assert_eq!(TrackQuery::new("hello").score(&hello), 3);
        assert_eq!(TrackQuery::new("руддщ").score(&hello), 2);
        assert_eq!(TrackQuery::new("platina").score(&platina), 2);
        assert_eq!(TrackQuery::new("платна").score(&platina), 1);
        assert_eq!(TrackQuery::new("stone").score(&platina), 0);
    }
}
