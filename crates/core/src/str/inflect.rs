//! English plurals and singulars of the last word of a name.

use super::Str;

const IRREGULAR: &[(&str, &str)] = &[
    ("person", "people"),
    ("child", "children"),
    ("man", "men"),
    ("woman", "women"),
    ("foot", "feet"),
    ("tooth", "teeth"),
    ("goose", "geese"),
    ("mouse", "mice"),
    ("ox", "oxen"),
    ("datum", "data"),
    ("medium", "media"),
    ("criterion", "criteria"),
    ("phenomenon", "phenomena"),
    ("curriculum", "curricula"),
    ("matrix", "matrices"),
    ("vertex", "vertices"),
    ("index", "indices"),
    ("appendix", "appendices"),
    ("quiz", "quizzes"),
    ("leaf", "leaves"),
    ("knife", "knives"),
    ("life", "lives"),
    ("wife", "wives"),
    ("half", "halves"),
    ("shelf", "shelves"),
    ("self", "selves"),
    ("wolf", "wolves"),
    ("thief", "thieves"),
    ("loaf", "loaves"),
    ("calf", "calves"),
    ("hero", "heroes"),
    ("potato", "potatoes"),
    ("tomato", "tomatoes"),
    ("echo", "echoes"),
    ("veto", "vetoes"),
    ("cactus", "cacti"),
    ("alumnus", "alumni"),
    ("stimulus", "stimuli"),
    ("movie", "movies"),
    ("cookie", "cookies"),
    ("zombie", "zombies"),
    ("tie", "ties"),
    ("pie", "pies"),
    ("die", "dies"),
    ("lie", "lies"),
    ("shoe", "shoes"),
    ("toe", "toes"),
    ("cache", "caches"),
    ("axe", "axes"),
    ("bus", "buses"),
    ("gas", "gases"),
    ("lens", "lenses"),
    ("canvas", "canvases"),
    ("atlas", "atlases"),
    ("alias", "aliases"),
    ("bias", "biases"),
];

const SAME: &[&str] = &[
    "sheep", "fish", "deer", "series", "species", "aircraft", "money", "rice", "information", "equipment", "news",
    "feedback", "software", "hardware", "metadata", "music", "traffic", "furniture", "luggage", "advice", "evidence",
    "knowledge", "research", "staff", "moose", "offspring", "police", "firmware", "progress",
];

/// Split a name before its last word: `blog_post` → (`blog_`, `post`),
/// `BlogPost` → (`Blog`, `Post`).
fn last_word(s: &str) -> (&str, &str) {
    let mut at = 0;
    let mut prev: Option<char> = None;
    for (i, c) in s.char_indices() {
        if c.is_uppercase() && prev.is_some_and(char::is_lowercase) {
            at = i;
        } else if !c.is_alphabetic() {
            at = i + c.len_utf8();
        }
        prev = Some(c);
    }
    s.split_at(at)
}

/// `new`, written like `old`: `Child` → `Children`, `CHILD` → `CHILDREN`.
fn like(old: &str, new: String) -> String {
    if old.chars().count() > 1 && old.chars().all(char::is_uppercase) {
        new.to_uppercase()
    } else if old.starts_with(char::is_uppercase) {
        new.upper_first()
    } else {
        new
    }
}

fn change(s: &str, to: fn(&str) -> String) -> String {
    let (first, word) = last_word(s);
    if word.is_empty() {
        return s.to_string();
    }
    format!("{first}{}", like(word, to(&word.to_lowercase())))
}

pub fn plural(s: &str) -> String {
    change(s, |w| {
        if SAME.contains(&w) || IRREGULAR.iter().any(|(_, many)| *many == w) {
            return w.into();
        }
        if let Some((_, many)) = IRREGULAR.iter().find(|(one, _)| *one == w) {
            return (*many).into();
        }
        let vowel_before = |w: &str| w.ends_with(['a', 'e', 'i', 'o', 'u']);
        if let Some(stem) = w.strip_suffix('y').filter(|stem| !stem.is_empty() && !vowel_before(stem)) {
            return format!("{stem}ies");
        }
        if let Some(stem) = w.strip_suffix("sis") {
            return format!("{stem}ses");
        }
        if is_plural(w) {
            return w.into();
        }
        if w.ends_with(['s', 'x', 'z']) || w.ends_with("ch") || w.ends_with("sh") {
            return format!("{w}es");
        }
        format!("{w}s")
    })
}

/// Whether a word ending in `s` already is a plural: `posts`, not `address` or `status`.
fn is_plural(w: &str) -> bool {
    w.len() > 3 && w.ends_with('s') && !["ss", "us", "is"].iter().any(|end| w.ends_with(end))
}

pub fn singular(s: &str) -> String {
    change(s, |w| {
        if SAME.contains(&w) || IRREGULAR.iter().any(|(one, _)| *one == w) {
            return w.into();
        }
        if let Some((one, _)) = IRREGULAR.iter().find(|(_, many)| *many == w) {
            return (*one).into();
        }
        if let Some(stem) = w.strip_suffix("ies").filter(|stem| stem.len() > 1) {
            return format!("{stem}y");
        }
        // analyses, bases, crises, diagnoses, hypotheses
        if ["analyses", "crises", "diagnoses", "theses", "hypotheses", "synopses", "oases", "ellipses", "emphases", "parentheses"].contains(&w) {
            return format!("{}is", &w[..w.len() - 2]);
        }
        if ["sses", "xes", "ches", "shes", "zzes", "uses"].iter().any(|end| w.ends_with(end)) && !keeps_e(w) {
            return w[..w.len() - 2].into();
        }
        if w.len() > 2 && w.ends_with('s') && !["ss", "us", "is"].iter().any(|end| w.ends_with(end)) {
            return w[..w.len() - 1].into();
        }
        w.into()
    })
}

/// Words in `-uses` and `-ches` whose singular ends in `e`: `houses`, `causes`.
fn keeps_e(w: &str) -> bool {
    ["houses", "causes", "clauses", "pauses", "excuses", "uses", "fuses", "spouses", "blouses", "warehouses", "releases", "niches", "aches", "headaches"]
        .contains(&w)
}
