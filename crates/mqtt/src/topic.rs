//! Topics: the addresses of messages, such as `home/kitchen/temperature`.

use chyabrung_core::{Error, Result};
use std::collections::HashMap;

/// A topic with more parts is refused: each part costs the broker memory.
pub(crate) const MOST_LEVELS: usize = 128;

fn well_formed(topic: &str) -> bool {
    !topic.is_empty() && topic.len() <= 65_535 && !topic.contains('\0') && topic.split('/').count() <= MOST_LEVELS
}

/// Whether messages can be sent to this topic: it has no `+` or `#`.
pub fn is_topic(topic: &str) -> bool {
    well_formed(topic) && !topic.contains(['+', '#'])
}

/// Whether one can subscribe to this: a topic, perhaps with `+` for one part
/// and `#` for all that follow.
pub fn is_filter(filter: &str) -> bool {
    if !well_formed(filter) {
        return false;
    }
    let last = filter.split('/').count() - 1;
    filter.split('/').enumerate().all(|(at, part)| match part {
        "+" => true,
        "#" => at == last,
        _ => !part.contains(['+', '#']),
    })
}

/// Whether the filter covers the topic. `+` is one part, `#` all that follow.
///
/// ```
/// # use chyabrung_mqtt::covers;
/// assert!(covers("home/+/temperature", "home/kitchen/temperature"));
/// assert!(covers("home/#", "home"));
/// assert!(!covers("#", "$SYS/broker"));
/// ```
pub fn covers(filter: &str, topic: &str) -> bool {
    if topic.starts_with('$') && filter.starts_with(['+', '#']) {
        return false;
    }
    let mut parts = topic.split('/');
    for part in filter.split('/') {
        match (part, parts.next()) {
            ("#", _) => return true,
            ("+", Some(_)) => {}
            (part, Some(name)) if part == name => {}
            _ => return false,
        }
    }
    parts.next().is_none()
}

/// Whether everything the filter `inner` can receive is covered by `outer`.
pub(crate) fn includes(outer: &str, inner: &str) -> bool {
    if inner.starts_with('$') && outer.starts_with(['+', '#']) {
        return false;
    }
    let mut parts = inner.split('/');
    for part in outer.split('/') {
        match (part, parts.next()) {
            ("#", _) => return true,
            ("+", Some(name)) if name != "#" => {}
            (part, Some(name)) if part == name => {}
            _ => return false,
        }
    }
    parts.next().is_none()
}

/// `$share/group/filter` as group and filter; other filters have no group.
/// `None` when it starts with `$share/` but is not complete.
pub(crate) fn split_share(filter: &str) -> Option<(Option<&str>, &str)> {
    let Some(rest) = filter.strip_prefix("$share/") else { return Some((None, filter)) };
    let (group, filter) = rest.split_once('/')?;
    (!group.is_empty() && !group.contains(['+', '#']) && !filter.is_empty()).then_some((Some(group), filter))
}

/// The topics of an app in one place: a pattern with names for its parts.
///
/// ```
/// # use chyabrung_mqtt::Topic;
/// let temperature = Topic::new("home/{room}/temperature")?;
/// assert_eq!(temperature.filter(), "home/+/temperature");
/// assert_eq!(temperature.with(&[("room", "kitchen")])?, "home/kitchen/temperature");
/// assert_eq!(temperature.read("home/kitchen/temperature").unwrap()["room"], "kitchen");
/// # Ok::<(), chyabrung_core::Error>(())
/// ```
///
/// `{rest...}` at the end stands for all parts that follow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Topic {
    pattern: String,
    filter: String,
    names: Vec<(usize, String, bool)>,
}

impl Topic {
    /// Read a pattern such as `home/{room}/temperature`. `+` and `#` work too.
    pub fn new(pattern: impl Into<String>) -> Result<Self> {
        let pattern = pattern.into();
        let mut names: Vec<(usize, String, bool)> = Vec::new();
        let mut filter = Vec::new();
        for (at, part) in pattern.split('/').enumerate() {
            let Some(name) = part.strip_prefix('{').and_then(|p| p.strip_suffix('}')) else {
                filter.push(part);
                continue;
            };
            let (name, rest) = name.strip_suffix("...").map_or((name, false), |n| (n, true));
            if name.is_empty() || names.iter().any(|(_, n, _)| n == name) {
                return Err(Error::internal(format!("the topic `{pattern}` needs a different name in each `{{...}}`")));
            }
            names.push((at, name.to_string(), rest));
            filter.push(if rest { "#" } else { "+" });
        }
        let filter = filter.join("/");
        if !is_filter(&filter) || filter.contains(['{', '}']) {
            return Err(Error::internal(format!(
                "`{pattern}` is not a topic: write it like `home/{{room}}/temperature`, with `#` or `{{rest...}}` only at the end"
            )));
        }
        Ok(Self { pattern, filter, names })
    }

    /// The pattern as it was written.
    pub fn pattern(&self) -> &str {
        &self.pattern
    }

    /// What to subscribe to: `home/+/temperature`.
    pub fn filter(&self) -> &str {
        &self.filter
    }

    /// The topic with these values. A value can't contain `/`, `+` or `#`.
    pub fn with(&self, values: &[(&str, &str)]) -> Result<String> {
        let mut parts: Vec<&str> = self.pattern.split('/').collect();
        for (at, name, rest) in &self.names {
            let value = values.iter().find(|(n, _)| n == name).map(|(_, v)| *v);
            let value = value.ok_or_else(|| Error::internal(format!("the topic `{}` needs a value for `{name}`", self.pattern)))?;
            if value.is_empty() || value.contains(['+', '#', '\0']) || (!rest && value.contains('/')) {
                return Err(Error::bad_request(format!("`{name}` can't be used in a topic")));
            }
            parts[*at] = value;
        }
        let topic = parts.join("/");
        match is_topic(&topic) {
            true => Ok(topic),
            false => Err(Error::internal(format!("`{topic}` has wildcards: messages go to one topic"))),
        }
    }

    /// The named parts of a topic, or `None` when it does not fit.
    pub fn read(&self, topic: &str) -> Option<HashMap<String, String>> {
        covers(&self.filter, topic).then(|| self.values(topic).into_iter().collect())
    }

    pub(crate) fn values(&self, topic: &str) -> Vec<(String, String)> {
        let parts: Vec<&str> = topic.split('/').collect();
        let value = |at: usize, rest: bool| match rest {
            true => parts.get(at..).unwrap_or_default().join("/"),
            false => parts.get(at).copied().unwrap_or_default().to_string(),
        };
        self.names.iter().map(|(at, name, rest)| (name.clone(), value(*at, *rest))).collect()
    }
}

/// Values by filter or topic, found without looking at each of them.
#[derive(Debug)]
pub(crate) struct Tree<T> {
    parts: HashMap<Box<str>, Tree<T>>,
    value: Option<T>,
}

impl<T> Default for Tree<T> {
    fn default() -> Self {
        Self { parts: HashMap::new(), value: None }
    }
}

impl<T> Tree<T> {
    pub(crate) fn get(&self, path: &str) -> Option<&T> {
        path.split('/').try_fold(self, |at, part| at.parts.get(part))?.value.as_ref()
    }

    pub(crate) fn entry(&mut self, path: &str) -> &mut Option<T> {
        &mut path.split('/').fold(self, |at, part| at.parts.entry(part.into()).or_default()).value
    }

    pub(crate) fn remove(&mut self, path: &str) -> Option<T> {
        fn step<'a, T>(at: &mut Tree<T>, mut rest: impl Iterator<Item = &'a str>) -> Option<T> {
            let Some(part) = rest.next() else { return at.value.take() };
            let next = at.parts.get_mut(part)?;
            let gone = step(next, rest);
            if next.value.is_none() && next.parts.is_empty() {
                at.parts.remove(part);
            }
            gone
        }
        step(self, path.split('/'))
    }

    /// The tree holds filters: visit those that cover `topic`.
    pub(crate) fn covering<'a>(&'a self, topic: &str, visit: &mut impl FnMut(&'a T)) {
        let parts: Vec<&str> = topic.split('/').collect();
        self.cover(&parts, topic.starts_with('$'), visit);
    }

    fn cover<'a>(&'a self, rest: &[&str], special: bool, visit: &mut impl FnMut(&'a T)) {
        if !special {
            if let Some(value) = self.parts.get("#").and_then(|t| t.value.as_ref()) {
                visit(value);
            }
        }
        let Some((part, rest)) = rest.split_first() else {
            if let Some(value) = &self.value {
                visit(value);
            }
            return;
        };
        if let Some(next) = self.parts.get(*part) {
            next.cover(rest, false, visit);
        }
        if !special {
            if let Some(next) = self.parts.get("+") {
                next.cover(rest, false, visit);
            }
        }
    }

    /// The tree holds topics: visit those that `filter` covers.
    pub(crate) fn covered<'a>(&'a self, filter: &str, visit: &mut impl FnMut(&'a T)) {
        let parts: Vec<&str> = filter.split('/').collect();
        self.within(&parts, true, visit);
    }

    fn within<'a>(&'a self, rest: &[&str], first: bool, visit: &mut impl FnMut(&'a T)) {
        let Some((part, rest)) = rest.split_first() else {
            if let Some(value) = &self.value {
                visit(value);
            }
            return;
        };
        let open = |name: &str| !(first && name.starts_with('$'));
        match *part {
            "#" => {
                if let Some(value) = &self.value {
                    visit(value);
                }
                for (_, next) in self.parts.iter().filter(|(name, _)| open(name)) {
                    next.within(&["#"], false, visit);
                }
            }
            "+" => {
                for (_, next) in self.parts.iter().filter(|(name, _)| open(name)) {
                    next.within(rest, false, visit);
                }
            }
            part => {
                if let Some(next) = self.parts.get(part) {
                    next.within(rest, false, visit);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILTERS: &[&str] = &["a/b", "a/+", "a/#", "+/b", "#", "+/+", "a", "+", "/", "+/", "$SYS/#", "$SYS/+", "a/+/c", "a//c", "/#"];
    const TOPICS: &[&str] = &["a/b", "a", "a/b/c", "a//c", "/", "b", "/a", "$SYS", "$SYS/x", "a/", "b/b"];

    #[test]
    fn filters_cover_topics_as_the_standard_says() {
        assert!(covers("sport/tennis/player1/#", "sport/tennis/player1"));
        assert!(covers("sport/+", "sport/"));
        assert!(!covers("sport/+", "sport"));
        assert!(covers("/+", "/finance"));
        assert!(!covers("+", "/finance"));
        assert!(!covers("#", "$SYS/a") && !covers("+/a", "$SYS/a"));
        assert!(covers("$SYS/#", "$SYS/a"));
    }

    #[test]
    fn trees_find_the_same_as_covers() {
        let mut filters = Tree::default();
        let mut topics = Tree::default();
        for f in FILTERS {
            *filters.entry(f) = Some(*f);
        }
        for t in TOPICS {
            *topics.entry(t) = Some(*t);
        }
        for t in TOPICS {
            let mut found = Vec::new();
            filters.covering(t, &mut |f| found.push(*f));
            found.sort();
            let mut expected: Vec<&str> = FILTERS.iter().copied().filter(|f| covers(f, t)).collect();
            expected.sort();
            assert_eq!(found, expected, "filters for {t}");
        }
        for f in FILTERS {
            let mut found = Vec::new();
            topics.covered(f, &mut |t| found.push(*t));
            found.sort();
            let mut expected: Vec<&str> = TOPICS.iter().copied().filter(|t| covers(f, t)).collect();
            expected.sort();
            assert_eq!(found, expected, "topics for {f}");
        }
        for f in FILTERS {
            assert_eq!(filters.remove(f), Some(*f));
        }
        assert!(filters.parts.is_empty(), "nothing is left behind");
    }

    #[test]
    fn odd_topics_are_refused() {
        assert!(is_filter("a/+/#") && is_filter("+") && is_topic("/"));
        for bad in ["", "a/#/b", "a+", "a/b#", "a\0"] {
            assert!(!is_filter(bad), "{bad:?}");
        }
        assert!(!is_topic("a/+") && !is_topic(&"/".repeat(60_000)));
        assert_eq!(split_share("$share/g/a/b"), Some((Some("g"), "a/b")));
        assert_eq!(split_share("$share/g"), None);
        assert_eq!(split_share("$share//a"), None);
    }

    #[test]
    fn a_filter_can_include_another() {
        assert!(includes("home/#", "home/+/x") && includes("home/+", "home/+") && includes("#", "a/#"));
        assert!(!includes("home/+", "home/#") && !includes("home/a", "home/+") && !includes("#", "$SYS/#"));
    }

    #[test]
    fn patterns_read_and_write_topics() {
        let topic = Topic::new("shop/{shop}/{rest...}").unwrap();
        assert_eq!(topic.filter(), "shop/+/#");
        assert_eq!(topic.read("shop/7/a/b").unwrap()["rest"], "a/b");
        assert!(topic.read("x/7").is_none());
        assert!(Topic::new("a/{x}/{x}").is_err() && Topic::new("a/{x...}/b").is_err() && Topic::new("a/{x").is_err());
        let room = Topic::new("home/{room}").unwrap();
        for bad in ["+", "#", "a/b", ""] {
            assert!(room.with(&[("room", bad)]).is_err(), "{bad}");
        }
    }
}
