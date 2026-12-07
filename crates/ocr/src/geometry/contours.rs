//! Connected components and their pixel-edge boundary loops
//! (`core/geometry/contours.ts`). This is not `OpenCV`'s `findContours`: every
//! closed loop of pixel-corner vertices is returned, holes included, without
//! simplification, in scan order then edge-insertion order.

use indexmap::IndexMap;

use super::Point;

/// BFS neighbour order of the reference (4-neighbours first, then diagonals).
const NEIGHBOURS_8: [(isize, isize); 8] = [(-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (1, -1), (-1, 1), (1, 1)];
const NEIGHBOURS_4: [(isize, isize); 4] = [(-1, 0), (1, 0), (0, -1), (0, 1)];

type Vertex = (usize, usize);

#[derive(Debug, Clone, Copy)]
struct Edge {
    start: Vertex,
    end: Vertex,
}

struct Grid<'a> {
    bitmap: &'a [bool],
    width: usize,
    height: usize,
}

impl Grid<'_> {
    fn neighbour(&self, x: usize, y: usize, (dx, dy): (isize, isize)) -> Option<(usize, usize)> {
        let nx = x.checked_add_signed(dx)?;
        let ny = y.checked_add_signed(dy)?;
        (nx < self.width && ny < self.height).then_some((nx, ny))
    }

    fn is_set(&self, x: usize, y: usize) -> bool {
        self.bitmap[y * self.width + x]
    }

    fn has_foreground(&self, x: usize, y: usize, delta: (isize, isize)) -> bool {
        self.neighbour(x, y, delta).is_some_and(|(nx, ny)| self.is_set(nx, ny))
    }

    fn is_boundary(&self, x: usize, y: usize) -> bool {
        NEIGHBOURS_4.iter().any(|&d| !self.has_foreground(x, y, d))
    }
}

/// Returns the boundary loops of every 8-connected component of `bitmap`
/// holding at least `min_area` pixels (and three boundary pixels).
pub(crate) fn find_contours(bitmap: &[bool], width: usize, height: usize, min_area: usize) -> Vec<Vec<Point>> {
    debug_assert_eq!(bitmap.len(), width * height);
    let grid = Grid { bitmap, width, height };
    let mut visited = vec![false; bitmap.len()];
    let mut contours = Vec::new();
    let mut queue: Vec<(usize, usize)> = Vec::new();

    for y in 0..height {
        for x in 0..width {
            let start = y * width + x;
            if !bitmap[start] || visited[start] {
                continue;
            }
            queue.clear();
            queue.push((x, y));
            visited[start] = true;
            let mut boundary = 0usize;
            let mut head = 0;
            while head < queue.len() {
                let (px, py) = queue[head];
                head += 1;
                if grid.is_boundary(px, py) {
                    boundary += 1;
                }
                for delta in NEIGHBOURS_8 {
                    if let Some((nx, ny)) = grid.neighbour(px, py, delta) {
                        let index = ny * width + nx;
                        if bitmap[index] && !visited[index] {
                            visited[index] = true;
                            queue.push((nx, ny));
                        }
                    }
                }
            }
            if queue.len() >= min_area && boundary >= 3 {
                contours.extend(trace_component_boundaries(&grid, &queue));
            }
        }
    }
    contours
}

fn trace_component_boundaries(grid: &Grid<'_>, pixels: &[(usize, usize)]) -> Vec<Vec<Point>> {
    let mut edges: Vec<Edge> = Vec::new();
    // Start vertex -> outgoing edge indices, iterated in first-insertion order like a JS `Map`.
    let mut by_start: IndexMap<Vertex, Vec<usize>> = IndexMap::new();
    let mut add = |start: Vertex, end: Vertex| {
        by_start.entry(start).or_default().push(edges.len());
        edges.push(Edge { start, end });
    };
    for &(x, y) in pixels {
        if !grid.has_foreground(x, y, (0, -1)) {
            add((x, y), (x + 1, y));
        }
        if !grid.has_foreground(x, y, (1, 0)) {
            add((x + 1, y), (x + 1, y + 1));
        }
        if !grid.has_foreground(x, y, (0, 1)) {
            add((x + 1, y + 1), (x, y + 1));
        }
        if !grid.has_foreground(x, y, (-1, 0)) {
            add((x, y + 1), (x, y));
        }
    }

    let mut visited = vec![false; edges.len()];
    let mut loops = Vec::new();
    for outgoing in by_start.values() {
        for &first in outgoing {
            if visited[first] {
                continue;
            }
            let ring = trace_loop(first, &edges, &by_start, &mut visited);
            if ring.len() >= 3 {
                loops.push(ring.into_iter().map(vertex_point).collect());
            }
        }
    }
    if loops.is_empty() {
        loops.push(pixels.iter().copied().map(vertex_point).collect());
    }
    loops
}

/// Follows unvisited edges from `first` until the walk returns to its start vertex.
/// At a vertex with several outgoing edges the first unvisited one wins.
fn trace_loop(
    first: usize,
    edges: &[Edge],
    by_start: &IndexMap<Vertex, Vec<usize>>,
    visited: &mut [bool],
) -> Vec<Vertex> {
    let start_vertex = edges[first].start;
    let mut ring = Vec::new();
    let mut current = Some(first);
    while let Some(edge) = current {
        if visited[edge] {
            break;
        }
        visited[edge] = true;
        ring.push(edges[edge].start);
        let end = edges[edge].end;
        current = by_start
            .get(&end)
            .and_then(|out| out.iter().copied().find(|&next| !visited[next]));
        if current.is_some() && end == start_vertex && ring.len() > 1 {
            break;
        }
    }
    ring
}

fn vertex_point((x, y): Vertex) -> Point {
    Point::new(x as f64, y as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bitmap(rows: &[&str]) -> (Vec<bool>, usize, usize) {
        let width = rows[0].len();
        let data = rows.iter().flat_map(|r| r.bytes().map(|b| b == b'#')).collect();
        (data, width, rows.len())
    }

    #[test]
    fn a_filled_rectangle_yields_one_loop_through_every_corner_vertex() {
        let (bits, w, h) = bitmap(&["..........", ".########.", ".########.", ".########.", ".........."]);
        let contours = find_contours(&bits, w, h, 20);
        assert_eq!(contours.len(), 1);
        // 8x3 pixels: 2*(8+3) unit edges, one vertex per edge, no simplification.
        assert_eq!(contours[0].len(), 22);
        assert_eq!(contours[0][0], Point::new(1.0, 1.0));
        assert_eq!(contours[0][1], Point::new(2.0, 1.0));
    }

    #[test]
    fn holes_are_traced_as_separate_loops() {
        let (bits, w, h) = bitmap(&["########", "#......#", "#......#", "#......#", "########"]);
        let contours = find_contours(&bits, w, h, 20);
        assert_eq!(contours.len(), 2, "outer boundary and hole");
    }

    #[test]
    fn small_components_are_dropped() {
        let (bits, w, h) = bitmap(&["###....", "###....", "......."]);
        assert_eq!(find_contours(&bits, w, h, 20).len(), 0);
        assert_eq!(find_contours(&bits, w, h, 6).len(), 1);
    }

    #[test]
    fn diagonal_pixels_belong_to_the_same_component() {
        let (bits, w, h) = bitmap(&["##..", "##..", "..##", "..##"]);
        let contours = find_contours(&bits, w, h, 8);
        // One component; its boundary pinches at the shared corner.
        assert_ne!(contours.len(), 0);
        let total: usize = contours.iter().map(Vec::len).sum();
        assert_eq!(total, 16);
    }
}
