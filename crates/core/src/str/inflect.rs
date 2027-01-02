//! English plurals and singulars of the last word of a name.

use super::ends_acronym;

const IRREGULAR: &[(&str, &str)] = &[
    ("goose", "geese"),
    ("mouse", "mice"),
    ("dormouse", "dormice"),
    ("louse", "lice"),
    ("ox", "oxen"),
    ("datum", "data"),
    ("medium", "media"),
    ("bacterium", "bacteria"),
    ("stratum", "strata"),
    ("memorandum", "memoranda"),
    ("erratum", "errata"),
    ("addendum", "addenda"),
    ("criterion", "criteria"),
    ("phenomenon", "phenomena"),
    ("curriculum", "curricula"),
    ("matrix", "matrices"),
    ("vertex", "vertices"),
    ("index", "indices"),
    ("appendix", "appendices"),
    ("quiz", "quizzes"),
    ("whiz", "whizzes"),
    ("fez", "fezzes"),
    ("topaz", "topazes"),
    ("leaf", "leaves"),
    ("cloverleaf", "cloverleaves"),
    ("life", "lives"),
    ("afterlife", "afterlives"),
    ("half", "halves"),
    ("elf", "elves"),
    ("hoof", "hooves"),
    ("scarf", "scarves"),
    ("dwarf", "dwarves"),
    ("thief", "thieves"),
    ("calf", "calves"),
    ("hero", "heroes"),
    ("potato", "potatoes"),
    ("tomato", "tomatoes"),
    ("echo", "echoes"),
    ("veto", "vetoes"),
    ("toe", "toes"),
    ("tiptoe", "tiptoes"),
    ("foe", "foes"),
    ("doe", "does"),
    ("hoe", "hoes"),
    ("woe", "woes"),
    ("floe", "floes"),
    ("aloe", "aloes"),
    ("oboe", "oboes"),
    ("canoe", "canoes"),
    ("cactus", "cacti"),
    ("fungus", "fungi"),
    ("nucleus", "nuclei"),
    ("radius", "radii"),
    ("alumnus", "alumni"),
    ("stimulus", "stimuli"),
    ("axis", "axes"),
    ("axe", "axes"),
    ("pickaxe", "pickaxes"),
    ("gas", "gases"),
    ("biogas", "biogases"),
    ("lens", "lenses"),
    ("canvas", "canvases"),
    ("atlas", "atlases"),
    ("alias", "aliases"),
    ("bias", "biases"),
    ("pancreas", "pancreases"),
    ("christmas", "christmases"),
    ("rhinoceros", "rhinoceroses"),
    ("thermos", "thermoses"),
    ("cosmos", "cosmoses"),
    ("iris", "irises"),
    ("pelvis", "pelvises"),
    ("trellis", "trellises"),
    ("mantis", "mantises"),
    ("penis", "penises"),
    ("yes", "yeses"),
    ("taxi", "taxis"),
    ("wiki", "wikis"),
    ("api", "apis"),
    ("kpi", "kpis"),
    ("uri", "uris"),
    ("gui", "guis"),
    ("cli", "clis"),
    ("ski", "skis"),
    ("kiwi", "kiwis"),
    ("emoji", "emojis"),
    ("bikini", "bikinis"),
    ("alibi", "alibis"),
    ("safari", "safaris"),
    ("sari", "saris"),
    ("roti", "rotis"),
    ("yeti", "yetis"),
    ("gnu", "gnus"),
    ("cpu", "cpus"),
    ("gpu", "gpus"),
    ("sku", "skus"),
    ("emu", "emus"),
    ("guru", "gurus"),
    ("haiku", "haikus"),
    ("bayou", "bayous"),
    ("caribou", "caribous"),
    ("bureau", "bureaus"),
    ("plateau", "plateaus"),
    ("tie", "ties"),
    ("necktie", "neckties"),
    ("pie", "pies"),
    ("magpie", "magpies"),
    ("die", "dies"),
    ("lie", "lies"),
    ("calorie", "calories"),
    ("hoodie", "hoodies"),
    ("foodie", "foodies"),
    ("goodie", "goodies"),
    ("birdie", "birdies"),
    ("indie", "indies"),
    ("roadie", "roadies"),
    ("brownie", "brownies"),
    ("genie", "genies"),
    ("beanie", "beanies"),
    ("meanie", "meanies"),
    ("smoothie", "smoothies"),
    ("rookie", "rookies"),
    ("junkie", "junkies"),
    ("selfie", "selfies"),
    ("newbie", "newbies"),
    ("freebie", "freebies"),
    ("zombie", "zombies"),
    ("pixie", "pixies"),
    ("hippie", "hippies"),
    ("groupie", "groupies"),
    ("yuppie", "yuppies"),
    ("cutie", "cuties"),
    ("sweetie", "sweeties"),
    ("auntie", "aunties"),
    ("sortie", "sorties"),
    ("homie", "homies"),
    ("techie", "techies"),
    ("veggie", "veggies"),
    ("doggie", "doggies"),
    ("collie", "collies"),
    ("goalie", "goalies"),
    ("talkie", "talkies"),
    ("prairie", "prairies"),
    ("lingerie", "lingeries"),
    ("menagerie", "menageries"),
    ("patisserie", "patisseries"),
    ("rotisserie", "rotisseries"),
    ("brasserie", "brasseries"),
];

/// Words that also end longer ones: `policeman`, `bookshelf`, `submenu`.
const ENDINGS: &[(&str, &str)] = &[
    ("person", "people"),
    ("child", "children"),
    ("man", "men"),
    ("foot", "feet"),
    ("tooth", "teeth"),
    ("wife", "wives"),
    ("knife", "knives"),
    ("shelf", "shelves"),
    ("self", "selves"),
    ("wolf", "wolves"),
    ("loaf", "loaves"),
    ("menu", "menus"),
    ("movie", "movies"),
    ("cookie", "cookies"),
    ("shoe", "shoes"),
    ("cache", "caches"),
    ("polis", "polises"),
];

/// Words that only look like they have one of the [`ENDINGS`]: `humans`, `specimens`.
const PLAIN: &[&str] = &[
    "human", "german", "roman", "shaman", "talisman", "ottoman", "norman", "caiman", "brahman", "specimen", "regimen",
    "abdomen", "omen", "acumen", "semen", "stamen", "hymen", "ramen", "lumen", "bitumen", "albumen", "amen",
];

const SAME: &[&str] = &[
    "sheep", "fish", "deer", "series", "species", "aircraft", "money", "rice", "information", "equipment", "news",
    "feedback", "software", "hardware", "metadata", "music", "traffic", "furniture", "luggage", "advice", "evidence",
    "knowledge", "research", "staff", "moose", "offspring", "police", "firmware", "progress", "wildlife", "bluetooth",
    "chaos", "tennis", "chassis", "corps", "headquarters", "trousers", "scissors", "jeans", "clothes", "analytics",
    "physics", "mathematics", "economics", "logistics", "politics", "athletics", "diabetes", "measles", "rabies",
    "sms", "gps", "dns", "cms", "aws", "tls", "vps", "ios", "pos", "sos", "https", "saas", "paas", "iaas",
];

/// Split a name before its last word: `blog_post` → (`blog_`, `post`),
/// `BlogPost` → (`Blog`, `Post`), `APIKey` → (`API`, `Key`).
fn last_word(s: &str) -> (&str, &str) {
    let mut at = 0;
    let mut prev: Option<char> = None;
    for (i, c) in s.char_indices() {
        let after = i + c.len_utf8();
        if c.is_uppercase() && (prev.is_some_and(char::is_lowercase) || ends_acronym(prev, &s[after..])) {
            at = i;
        } else if !c.is_alphabetic() {
            at = after;
        }
        prev = Some(c);
    }
    s.split_at(at)
}

/// `new`, written like `old`: `Child` → `Children`, `CHILD` → `CHILDREN`, `IDs` → `ID`.
fn like(old: &str, new: &str) -> String {
    if old.chars().count() > 1 && old.chars().all(char::is_uppercase) {
        return new.to_uppercase();
    }
    let kept = old.chars().zip(new.chars()).take_while(|(o, n)| o.to_lowercase().eq([*n])).count();
    old.chars().take(kept).chain(new.chars().skip(kept)).collect()
}

fn change(s: &str, to: fn(&str) -> String) -> String {
    let (first, word) = last_word(s);
    if word.is_empty() {
        return s.to_string();
    }
    format!("{first}{}", like(word, &to(&word.to_lowercase())))
}

fn ends_with_any(w: &str, ends: &[&str]) -> bool {
    ends.iter().any(|end| w.ends_with(end))
}

pub fn plural(s: &str) -> String {
    change(s, |w| {
        let regular = PLAIN.contains(&w);
        let known = IRREGULAR.iter().any(|(_, many)| *many == w) || ENDINGS.iter().any(|(_, many)| w.ends_with(many));
        if SAME.contains(&w) || (known && !regular) {
            return w.into();
        }
        if let Some((_, many)) = IRREGULAR.iter().find(|(one, _)| *one == w) {
            return (*many).into();
        }
        if let Some((stem, many)) = ENDINGS.iter().find_map(|(one, many)| Some((w.strip_suffix(one)?, many))).filter(|_| !regular) {
            return format!("{stem}{many}");
        }
        let keeps_y = |stem: &str| stem.is_empty() || (stem.ends_with(['a', 'e', 'i', 'o', 'u']) && !stem.ends_with("qu"));
        if let Some(stem) = w.strip_suffix('y').filter(|stem| !keeps_y(stem)) {
            return format!("{stem}ies");
        }
        if let Some(stem) = w.strip_suffix("sis") {
            return format!("{stem}ses");
        }
        if is_plural(w) {
            return w.into();
        }
        // The `ch` of `stomach` is a `k`.
        let hard = ends_with_any(w, &["stomach", "epoch", "monarch", "patriarch", "matriarch", "oligarch", "eunuch", "tech", "loch"]);
        if ends_with_any(w, &["s", "x", "z", "ch", "sh"]) && !hard {
            return format!("{w}es");
        }
        format!("{w}s")
    })
}

/// Whether a word ending in `s` already is a plural: `posts`, not `address` or `status`.
fn is_plural(w: &str) -> bool {
    w.len() > 2 && w.ends_with('s') && !ends_with_any(w, &["ss", "us", "is"])
}

pub fn singular(s: &str) -> String {
    change(s, |w| {
        let known = IRREGULAR.iter().any(|(one, _)| *one == w) || ENDINGS.iter().any(|(one, _)| w.ends_with(one));
        if SAME.contains(&w) || PLAIN.contains(&w) || known {
            return w.into();
        }
        if let Some((one, _)) = IRREGULAR.iter().find(|(_, many)| *many == w) {
            return (*one).into();
        }
        if let Some((stem, one)) = ENDINGS.iter().find_map(|(one, many)| Some((w.strip_suffix(many)?, one))) {
            return format!("{stem}{one}");
        }
        if let Some(stem) = w.strip_suffix("ies").filter(|stem| stem.len() > 1) {
            return format!("{stem}y");
        }
        if ends_with_any(w, GREEK) {
            return format!("{}is", &w[..w.len() - 2]);
        }
        if ends_with_any(w, &["sses", "xes", "ches", "shes", "zzes", "tzes", "uses", "oes"]) && !keeps_e(w) {
            return w[..w.len() - 2].into();
        }
        if is_plural(w) {
            return w[..w.len() - 1].into();
        }
        w.into()
    })
}

/// Plurals of words in `-sis`: `analyses`, `hypotheses`, `diagnoses`.
const GREEK: &[&str] =
    &["lyses", "theses", "crises", "gnoses", "synopses", "oases", "ellipses", "emphases", "nemeses", "geneses", "neuroses", "psychoses"];

/// Words whose singular ends in `e`: `houses`, `causes`, `headaches`.
fn keeps_e(w: &str) -> bool {
    const WORDS: &[&str] = &[
        "uses", "reuses", "misuses", "abuses", "excuses", "accuses", "muses", "ruses", "hypotenuses", "masseuses", "niches", "aches",
        "headaches", "toothaches", "backaches", "heartaches", "stomachaches", "earaches", "moustaches", "mustaches", "avalanches",
        "quiches", "creches", "pastiches", "douches", "brioches", "cliches", "psyches", "tranches", "finesses", "crevasses",
        "impasses", "posses", "mousses", "fosses",
    ];
    WORDS.contains(&w) || ends_with_any(w, &["ouses", "auses", "fuses", "cluses"])
}
