//! Draws cards with rows and the lines between them as an SVG picture, and as
//! a page to look around in. What they mean is up to each diagram.

use crate::layout::{layout, Line as Way, Point, Rect, Size};
use std::fmt::Write;

const ROW: f64 = 24.0;
const HEAD: f64 = 36.0;
const MARGIN: f64 = 32.0;
/// The width of a letter in the monospace font at 12 px.
const LETTER: f64 = 7.25;

const STYLE: &str = include_str!("diagram.css");
const PAGE: &str = include_str!("page.html");

#[derive(Debug, Default)]
pub struct Row {
    /// `PK` or `GET`, in front of the text.
    pub mark: String,
    /// A class of `diagram.css` for the color of the mark.
    pub tone: &'static str,
    pub text: String,
    /// On the right.
    pub note: String,
}

#[derive(Debug, Default)]
pub struct Card {
    pub title: String,
    pub note: String,
    pub rows: Vec<Row>,
}

/// The sign at the end of a line, drawn for a line that leaves to the right.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Sign {
    One,
    OneOrNone,
    Many,
    Arrow,
    None,
}

/// A line between rows, or between titles where there is no row. The card of
/// `to` is placed left of the one of `from`.
#[derive(Debug)]
pub struct Line {
    pub from: (usize, Option<usize>),
    pub to: (usize, Option<usize>),
    pub signs: (Sign, Sign),
    /// Whether many rows belong to one: shows `1:N` or `1:1`.
    pub many: Option<bool>,
    pub dashed: bool,
    pub title: String,
}

#[derive(Debug, Default)]
pub struct Picture {
    pub cards: Vec<Card>,
    pub lines: Vec<Line>,
    /// The card that goes to the top left.
    pub first: Option<usize>,
}

/// The words of a page.
pub struct Words<'a> {
    pub app: &'a str,
    /// `er`, in the names of files.
    pub kind: &'a str,
    /// `3 tables, 2 relations`
    pub about: String,
    /// `table`, for "Find a table".
    pub thing: &'a str,
    /// The same as a list, in HTML. The page then starts with it.
    pub list: String,
}

pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// `1 table`, `2 tables`
pub fn count(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

fn width(text: &str) -> f64 {
    text.chars().map(|c| if c.is_ascii() { LETTER } else { LETTER * 1.8 }).sum()
}

impl Card {
    /// Where the text of the rows starts.
    fn indent(&self) -> f64 {
        let longest = self.rows.iter().map(|r| r.mark.chars().count()).max().unwrap_or(0);
        if longest == 0 { 12.0 } else { (longest as f64 * 6.2 + 22.0).max(44.0) }
    }

    fn size(&self) -> Size {
        let gap = |note: &str| if note.is_empty() { 12.0 } else { 36.0 };
        let rows = self.rows.iter().map(|r| self.indent() + width(&r.text) + gap(&r.note) + width(&r.note));
        let head = 12.0 + width(&self.title) * 1.1 + gap(&self.note) + width(&self.note);
        Size { width: rows.fold(head.max(180.0), f64::max).ceil(), height: HEAD + ROW * self.rows.len() as f64 + 6.0 }
    }
}

/// The middle of a row, or of the title.
fn middle(row: Option<usize>) -> f64 {
    row.map_or(HEAD / 2.0, |i| HEAD + ROW * (i as f64 + 0.5))
}

fn path(points: &[Point]) -> String {
    let mut d = format!("M{:.1} {:.1}", points[0].0, points[0].1);
    for (n, pair) in points.windows(2).enumerate() {
        let ((x1, y1), (x2, y2)) = (pair[0], pair[1]);
        if n % 2 == 1 {
            let _ = write!(d, "L{x2:.1} {y2:.1}");
        } else {
            let middle = (x1 + x2) / 2.0;
            let _ = write!(d, "C{middle:.1} {y1:.1} {middle:.1} {y2:.1} {x2:.1} {y2:.1}");
        }
    }
    d
}

/// The sign at one end, turned to the side the line leaves to.
fn sign(sign: Sign, ((x, y), way): (Point, f64)) -> String {
    let shape = match sign {
        Sign::One => "<path d=\"M7 -5v10M11 -5v10\"/>",
        Sign::OneOrNone => "<path d=\"M7 -5v10\"/><circle cx=\"14\" r=\"3.5\"/>",
        Sign::Many => "<path d=\"M0 -5L11 0L0 5\"/><circle cx=\"15\" r=\"3.5\"/>",
        Sign::Arrow => "<path d=\"M9 -4.5L1 0L9 4.5\"/>",
        Sign::None => "",
    };
    format!("<g class=\"end-sign\" transform=\"translate({x:.1} {y:.1}) scale({way} 1)\">{shape}</g>")
}

/// How many rows there are at each end, in the order one reads the line.
fn ratio(many: Option<bool>, from_is_left: bool, (x, y): Point) -> String {
    let text = match (many, from_is_left) {
        (None, _) => return String::new(),
        (Some(false), _) => "1:1",
        (Some(true), true) => "N:1",
        (Some(true), false) => "1:N",
    };
    format!("<g class=\"ratio\" transform=\"translate({x:.1} {y:.1})\"><rect x=\"-14\" y=\"-8\" width=\"28\" height=\"16\" rx=\"8\"/><text y=\"3.5\">{text}</text></g>")
}

fn draw_line(line: &Line, points: &[Point], boxes: &[Rect], out: &mut String) {
    let (from_row, to_row) = (middle(line.from.1), middle(line.to.1));
    let (d, from, to, ratio) = if points.is_empty() {
        // A card that points to itself: a loop on its right side.
        let b = boxes[line.from.0];
        let x = b.x + b.width;
        let (from, to) = (b.y + from_row, b.y + to_row);
        let to = if (from - to).abs() < 1.0 { b.y + HEAD / 2.0 } else { to };
        let d = format!("M{x:.1} {from:.1}C{0:.1} {from:.1} {0:.1} {to:.1} {x:.1} {to:.1}", x + 52.0);
        (d, ((x, from), 1.0), ((x, to), 1.0), ratio(line.many, false, (x + 39.0, (from + to) / 2.0)))
    } else {
        let (first, last) = (points[0], points[points.len() - 1]);
        let way = (points[1].0 - first.0).signum();
        // A quarter of the way along the first curve: there the lines to one card are apart.
        let next = points[1];
        let at = (first.0 * 0.703 + next.0 * 0.297, first.1 * 0.844 + next.1 * 0.156);
        (path(points), (first, way), (last, -way), ratio(line.many, way > 0.0, at))
    };
    let _ = write!(
        out,
        "<g class=\"{}\" data-from=\"{}\" data-to=\"{}\" data-rows=\"{from_row} {to_row}\" data-many=\"{}\"><title>{}</title>\
         <path class=\"hit\" d=\"{d}\"/><path class=\"line\" d=\"{d}\"/>{}{}{ratio}</g>",
        if line.dashed { "link dashed" } else { "link" },
        line.from.0,
        line.to.0,
        line.many == Some(true),
        escape(&line.title),
        sign(line.signs.0, from),
        sign(line.signs.1, to),
    );
}

fn draw_card(number: usize, card: &Card, b: Rect, out: &mut String) {
    let (title, note) = (escape(&card.title), escape(&card.note));
    let _ = write!(
        out,
        "<g class=\"table\" data-table=\"{number}\" transform=\"translate({:.1} {:.1})\">\
         <rect class=\"box\" width=\"{w:.1}\" height=\"{:.1}\" rx=\"6\"/><path class=\"rule\" d=\"M0 {HEAD}H{w:.1}\"/>\
         <text class=\"name\" x=\"12\" y=\"23\">{title}</text><text class=\"soft end\" x=\"{:.1}\" y=\"23\">{note}</text>",
        b.x,
        b.y,
        b.height,
        b.width - 12.0,
        w = b.width,
    );
    let indent = card.indent();
    for (i, row) in card.rows.iter().enumerate() {
        let y = HEAD + ROW * i as f64 + 16.0;
        if !row.mark.is_empty() {
            let _ = write!(out, "<text class=\"mark {}\" x=\"12\" y=\"{y}\">{}</text>", row.tone, escape(&row.mark));
        }
        let _ = write!(out, "<text class=\"row\" x=\"{indent:.1}\" y=\"{y}\">{}</text>", escape(&row.text));
        if !row.note.is_empty() {
            let _ = write!(out, "<text class=\"soft end\" x=\"{:.1}\" y=\"{y}\">{}</text>", b.width - 12.0, escape(&row.note));
        }
    }
    out.push_str("</g>");
}

/// The picture as a file of its own.
pub fn svg(picture: &Picture) -> String {
    let sizes: Vec<Size> = picture.cards.iter().map(Card::size).collect();
    let ways: Vec<Way> = picture.lines.iter().map(|l| Way { from: (l.from.0, middle(l.from.1)), to: (l.to.0, middle(l.to.1)) }).collect();
    let placed = layout(&sizes, &ways, picture.first);
    // Loops of cards that point to themselves need room on the right.
    let (w, h) = (placed.width + MARGIN * 2.0 + 20.0, placed.height + MARGIN * 2.0);
    let mut out = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" class=\"chy-diagram\" width=\"{w:.0}\" height=\"{h:.0}\" viewBox=\"{0:.0} {0:.0} {w:.0} {h:.0}\" role=\"img\" \
         aria-label=\"Diagram\"><style>{STYLE}</style><rect class=\"paper\" x=\"{0:.0}\" y=\"{0:.0}\" width=\"{w:.0}\" height=\"{h:.0}\"/>",
        -MARGIN
    );
    for (line, points) in picture.lines.iter().zip(&placed.lines) {
        draw_line(line, points, &placed.boxes, &mut out);
    }
    for (i, (card, b)) in picture.cards.iter().zip(&placed.boxes).enumerate() {
        draw_card(i, card, *b, &mut out);
    }
    out.push_str("</svg>\n");
    out
}

/// A page with the picture: search, zoom, and what belongs to one card.
pub fn page(picture: &Picture, words: &Words) -> String {
    let page = PAGE.replace("{kind}", words.kind).replace("{thing}", words.thing).replace("{about}", &words.about).replace("{app}", &escape(words.app));
    // These last, each at its own place: a route can be called `/{app}` or `/{svg}`.
    let (top, rest) = page.split_once("{list}").expect("a place for the list");
    let (middle, end) = rest.split_once("{svg}").expect("a place for the picture");
    [top, &words.list, middle, &svg(picture), end].concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_escaped_and_everything_is_drawn() {
        let row = |text: &str| Row { text: text.into(), note: "Vec<String>".into(), ..Row::default() };
        let card = |title: &str| Card { title: title.into(), rows: vec![row("id"), row("parent_id")], ..Card::default() };
        let line = |from, to, many| Line { from: (from, Some(1)), to: (to, None), signs: (Sign::Many, Sign::One), many, dashed: false, title: "a<b".into() };
        let picture = Picture { cards: vec![card("a<b"), card("c")], lines: vec![line(0, 1, Some(true)), line(1, 1, None)], first: None };
        let page = page(&picture, &Words { app: "<my app>", kind: "er", about: count(2, "table"), thing: "table", list: "/{svg}".into() });
        assert!(page.contains("a&lt;b") && page.contains("Vec&lt;String&gt;") && page.contains("&lt;my app&gt;"));
        assert!(!page.contains("a<b") && !page.contains("<my app>") && page.contains("2 tables") && page.contains("Find a table"));
        assert_eq!((page.matches("class=\"table\"").count(), page.matches("class=\"link\"").count()), (2, 2));
        assert_eq!(page.matches("class=\"ratio\"").count(), 1, "only lines with a ratio show one");
        assert!(!svg(&picture).contains("NaN") && page.matches("{svg}").count() == 1);
    }
}
