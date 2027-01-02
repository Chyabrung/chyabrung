//! Where each box goes and how the lines run. Tables that others point to are
//! left of those, and lines go around the boxes between two tables.

/// A box to place. Its links leave at a height inside it.
#[derive(Debug, Clone, Copy)]
pub struct Size {
    pub width: f64,
    pub height: f64,
}

/// A line from a box to another: their numbers, and the height inside each.
#[derive(Debug, Clone, Copy)]
pub struct Line {
    pub from: (usize, f64),
    pub to: (usize, f64),
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

pub type Point = (f64, f64);

#[derive(Debug, Default)]
pub struct Layout {
    pub boxes: Vec<Rect>,
    /// The points of each line, from `from` to `to`. Every second part, starting
    /// with the first, crosses the gap between two columns.
    pub lines: Vec<Vec<Point>>,
    pub width: f64,
    pub height: f64,
}

const GAP_X: f64 = 120.0;
const GAP_Y: f64 = 28.0;
/// The room a line needs when it passes boxes.
const LANE: f64 = 14.0;

/// A box, or the place where a line passes a column.
struct Node {
    layer: usize,
    y: f64,
    height: f64,
    /// Nodes beside it, with the height on this one and on that one.
    near: Vec<(usize, f64, f64)>,
}

/// Groups of boxes with lines between them.
fn groups(count: usize, lines: &[Line]) -> Vec<Vec<usize>> {
    let mut group: Vec<usize> = (0..count).collect();
    for l in lines {
        let (a, b) = (group[l.from.0], group[l.to.0]);
        group.iter_mut().filter(|g| **g == b).for_each(|g| *g = a);
    }
    let mut out: Vec<Vec<usize>> = vec![Vec::new(); count];
    (0..count).for_each(|i| out[group[i]].push(i));
    out.retain(|g| !g.is_empty());
    out
}

/// The boxes so that lines go forward, as far as circles allow.
fn in_order(members: &[usize], lines: &[Line]) -> Vec<usize> {
    let mut left = members.to_vec();
    let mut out = Vec::new();
    while !left.is_empty() {
        let waits = |i: usize| lines.iter().filter(|l| l.from.0 == i && l.to.0 != i && left.contains(&l.to.0)).count();
        let wanted = |i: usize| lines.iter().filter(|l| l.to.0 == i && l.from.0 != i && left.contains(&l.from.0)).count();
        let next = (0..left.len()).min_by_key(|n| (waits(left[*n]), usize::MAX - wanted(left[*n]))).expect("not empty");
        out.push(left.remove(next));
    }
    out
}

/// Move the nodes of a column to where they want to be, without overlaps.
fn place(nodes: &mut [Node], column: &[usize], wanted: &[f64]) {
    let gap = |a: &Node, b: &Node| if a.height > LANE && b.height > LANE { GAP_Y } else { LANE };
    let mut down = wanted.to_vec();
    for i in 1..column.len() {
        let (above, this) = (&nodes[column[i - 1]], &nodes[column[i]]);
        down[i] = down[i].max(down[i - 1] + above.height + gap(above, this));
    }
    let mut up = wanted.to_vec();
    for i in (0..column.len().saturating_sub(1)).rev() {
        let (this, below) = (&nodes[column[i]], &nodes[column[i + 1]]);
        up[i] = up[i].min(up[i + 1] - this.height - gap(this, below));
    }
    // Both keep the distances, so the middle does too.
    for (i, n) in column.iter().enumerate() {
        nodes[*n].y = (down[i] + up[i]) / 2.0;
    }
}

/// Place one group. Writes into `out`, with the corner at 0, 0.
fn group(members: &[usize], sizes: &[Size], lines: &[Line], out: &mut Layout) -> Size {
    let order = in_order(members, lines);
    let rank = |i: usize| order.iter().position(|o| *o == i).expect("a member");
    let area: f64 = members.iter().map(|m| (sizes[*m].height + GAP_Y) * (sizes[*m].width + GAP_X)).sum();
    let tallest = members.iter().map(|m| sizes[*m].height).fold(0.0, f64::max);
    let limit = tallest.max(area.sqrt() * 0.9);

    let mut nodes: Vec<Node> = Vec::new();
    let mut filled: Vec<f64> = Vec::new();
    for (n, i) in order.iter().enumerate() {
        let before = lines.iter().filter_map(|l| match (l.from.0 == *i, l.to.0 == *i) {
            (true, false) => Some(rank(l.to.0)),
            (false, true) => Some(rank(l.from.0)),
            _ => None,
        });
        let mut layer = before.filter(|r| *r < n).map(|r| nodes[r].layer + 1).max().unwrap_or(0);
        let height = sizes[*i].height;
        // A full column continues in the next one.
        while filled.get(layer).is_some_and(|f| *f > 0.0 && f + height > limit) {
            layer += 1;
        }
        filled.resize(filled.len().max(layer + 1), 0.0);
        nodes.push(Node { layer, y: filled[layer], height, near: Vec::new() });
        filled[layer] += height + GAP_Y;
    }

    // A line over several columns gets a place in each one between.
    let mut paths: Vec<(usize, bool, Vec<usize>)> = Vec::new();
    for (number, l) in lines.iter().enumerate().filter(|(_, l)| l.from.0 != l.to.0 && members.contains(&l.from.0)) {
        let (a, b) = ((rank(l.from.0), l.from.1), (rank(l.to.0), l.to.1));
        let turned = nodes[a.0].layer > nodes[b.0].layer;
        let (start, end) = if turned { (b, a) } else { (a, b) };
        let mut path = vec![start.0];
        let mut last = start;
        let between = nodes[start.0].layer + 1..nodes[end.0].layer;
        for (layer, y) in filled.iter_mut().enumerate().filter(|(layer, _)| between.contains(layer)) {
            nodes.push(Node { layer, y: *y, height: 0.0, near: Vec::new() });
            *y += LANE;
            let this = (nodes.len() - 1, 0.0);
            nodes[last.0].near.push((this.0, last.1, this.1));
            nodes[this.0].near.push((last.0, this.1, last.1));
            path.push(this.0);
            last = this;
        }
        nodes[last.0].near.push((end.0, last.1, end.1));
        nodes[end.0].near.push((last.0, end.1, last.1));
        path.push(end.0);
        paths.push((number, turned, path));
    }

    let mut columns: Vec<Vec<usize>> = vec![Vec::new(); filled.len()];
    (0..nodes.len()).for_each(|n| columns[nodes[n].layer].push(n));
    for round in 0..24 {
        let mut turn: Vec<usize> = (0..columns.len()).collect();
        if round % 2 == 1 {
            turn.reverse();
        }
        for c in turn {
            let wish = |n: usize| {
                let node = &nodes[n];
                let sum: f64 = node.near.iter().map(|(other, here, there)| nodes[*other].y + there - here).sum();
                if node.near.is_empty() { node.y } else { sum / node.near.len() as f64 }
            };
            // First find the order with the fewest crossings, then only straighten.
            if round < 16 {
                let middle = |n: usize| wish(n) + nodes[n].height / 2.0;
                columns[c].sort_by(|a, b| middle(*a).total_cmp(&middle(*b)));
            }
            let wanted: Vec<f64> = columns[c].iter().map(|n| wish(*n)).collect();
            place(&mut nodes, &columns[c], &wanted);
        }
    }

    let top = nodes.iter().map(|n| n.y).fold(f64::INFINITY, f64::min);
    nodes.iter_mut().for_each(|n| n.y -= top);
    let width_of = |c: &Vec<usize>| c.iter().filter_map(|n| order.get(*n)).map(|i| sizes[*i].width).fold(0.0, f64::max);
    let mut lefts = Vec::new();
    let mut x = 0.0;
    for column in &columns {
        lefts.push((x, width_of(column)));
        x += width_of(column) + GAP_X;
    }
    for (n, i) in order.iter().enumerate() {
        let (x, width) = lefts[nodes[n].layer];
        out.boxes[*i] = Rect { x, y: nodes[n].y, width, height: nodes[n].height };
    }
    for (number, turned, path) in paths {
        let l = lines[number];
        let (start, end) = if turned { (l.to, l.from) } else { (l.from, l.to) };
        let mut points = Vec::new();
        for (step, n) in path.iter().enumerate() {
            let (x, width) = lefts[nodes[*n].layer];
            if step > 0 {
                points.push((x, nodes[*n].y + if step + 1 == path.len() { end.1 } else { 0.0 }));
            }
            if step + 1 < path.len() {
                points.push((x + width, nodes[*n].y + if step == 0 { start.1 } else { 0.0 }));
            }
        }
        if turned {
            points.reverse();
        }
        out.lines[number] = points;
    }
    let height = nodes.iter().map(|n| n.y + n.height).fold(0.0, f64::max);
    Size { width: x - GAP_X, height }
}

/// Place all boxes, with `first` and what it is connected to at the top left.
/// Lines to the box itself get no points.
pub fn layout(sizes: &[Size], lines: &[Line], first: Option<usize>) -> Layout {
    let mut out = Layout { boxes: vec![Rect::default(); sizes.len()], lines: vec![Vec::new(); lines.len()], ..Layout::default() };
    let mut placed: Vec<(Vec<usize>, Size)> = Vec::new();
    for members in groups(sizes.len(), lines) {
        let size = group(&members, sizes, lines, &mut out);
        placed.push((members, size));
    }
    // The connected tables first, then the single ones by height.
    let later = |members: &[usize]| !first.is_some_and(|f| members.contains(&f));
    placed.sort_by(|(a, x), (b, y)| later(a).cmp(&later(b)).then(b.len().cmp(&a.len())).then(y.height.total_cmp(&x.height)));
    let area: f64 = placed.iter().map(|(_, s)| (s.width + GAP_X) * (s.height + GAP_X)).sum();
    let widest = placed.iter().map(|(_, s)| s.width).fold(0.0, f64::max).max(area.sqrt() * 1.3);
    let (mut x, mut y, mut row) = (0.0, 0.0, 0.0);
    for (members, size) in placed {
        if x > 0.0 && x + size.width > widest {
            (x, y, row) = (0.0, y + row + GAP_Y * 2.0, 0.0);
        }
        for m in &members {
            out.boxes[*m].x += x;
            out.boxes[*m].y += y;
        }
        for (_, points) in lines.iter().zip(&mut out.lines).filter(|(l, _)| members.contains(&l.from.0)) {
            points.iter_mut().for_each(|p| *p = (p.0 + x, p.1 + y));
        }
        out.width = out.width.max(x + size.width);
        out.height = out.height.max(y + size.height);
        x += size.width + GAP_X / 2.0;
        row = f64::max(row, size.height);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(from: usize, to: usize) -> Line {
        Line { from: (from, 20.0), to: (to, 20.0) }
    }

    fn verify(count: usize, lines: &[Line]) -> Layout {
        let sizes: Vec<Size> = (0..count).map(|i| Size { width: 200.0, height: 60.0 + (i * 37 % 200) as f64 }).collect();
        let l = layout(&sizes, lines, None);
        for (i, a) in l.boxes.iter().enumerate() {
            assert!(a.x >= 0.0 && a.y >= 0.0 && a.x + a.width <= l.width + 0.1 && a.y + a.height <= l.height + 0.1, "{i} is outside: {a:?}");
            for (j, b) in l.boxes.iter().enumerate().skip(i + 1) {
                let apart = a.x + a.width <= b.x || b.x + b.width <= a.x || a.y + a.height <= b.y || b.y + b.height <= a.y;
                assert!(apart, "{i} and {j} overlap: {a:?} {b:?}");
            }
        }
        for (n, points) in l.lines.iter().enumerate().filter(|(n, _)| lines[*n].from.0 != lines[*n].to.0) {
            let (from, to) = (l.boxes[lines[n].from.0], l.boxes[lines[n].to.0]);
            let at = |p: Point, r: Rect| (p.1 - r.y - 20.0).abs() < 0.1 && ((p.0 - r.x).abs() < 0.1 || (p.0 - r.x - r.width).abs() < 0.1);
            assert!(points.len() % 2 == 0 && at(points[0], from) && at(*points.last().unwrap(), to), "line {n}: {points:?}");
            // Where it passes a column, no box is in the way.
            for pass in points[1..points.len() - 1].chunks(2) {
                let (x, y) = ((pass[0].0 + pass[1].0) / 2.0, pass[0].1);
                let hit = l.boxes.iter().position(|b| x > b.x && x < b.x + b.width && y > b.y && y < b.y + b.height);
                assert_eq!(hit, None, "line {n} goes through a box");
            }
        }
        l
    }

    #[test]
    fn parents_are_left_of_their_children() {
        let l = verify(4, &[line(1, 0), line(2, 1), line(2, 0), line(3, 3)]);
        assert!(l.boxes[0].x < l.boxes[1].x && l.boxes[1].x < l.boxes[2].x);
        assert_eq!(l.lines[2].len(), 4, "it passes the column between");
    }

    #[test]
    fn circles_and_big_apps_work() {
        verify(0, &[]);
        let same = Size { width: 200.0, height: 60.0 };
        let placed = layout(&[same; 3], &[line(0, 1)], Some(2));
        assert_eq!((placed.boxes[2].x, placed.boxes[2].y), (0.0, 0.0));
        verify(1, &[]);
        verify(3, &[line(0, 1), line(1, 2), line(2, 0)]);
        let star: Vec<Line> = (1..60).map(|i| line(i, 0)).collect();
        let l = verify(60, &star);
        assert!(l.height < 5000.0, "60 tables are not one column: {}", l.height);
        let mixed: Vec<Line> = (1..120).flat_map(|i| [line(i, i / 3), line(i, (i * 7) % 120)]).collect();
        verify(150, &mixed);
    }
}
