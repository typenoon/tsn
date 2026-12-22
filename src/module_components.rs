//! Static module cycles in the emitted program. A checked build consumes the
//! TypeScript resolver's certificate. A standalone Rust build uses Tarjan.
use std::io::{BufRead, Error, Read, Result};

pub fn native_ranks(edges: &[Vec<u32>]) -> Vec<usize> {
    let mut ranks = vec![0; edges.len()];
    for (rank, component) in crate::predict::sccs(edges.len(), edges).into_iter().rev().enumerate() {
        for v in component { ranks[v as usize] = rank; }
    }
    ranks
}

/// A cyclic module is pending from DFS entry until its entire component
/// finishes. A throw in this interval fails it, even after its own body
/// returned. A sibling that hasn't been entered must remain untouched.
/// Both positions index the existing postorder, with events before bodies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CycleEvent {
    Enter { at: usize, member: usize },
    Commit { at: usize, member: usize },
}

/// Recover the intervals of selected members in a DFS forest. Edges
/// outside the plan point to dependencies already evaluated at startup.
/// A singleton can be active while one of its dependencies calls back.
pub fn evaluation_events(
    edges: &[Vec<u32>], ranks: &[usize], order: &[usize], roots: &[usize],
    mut track: impl FnMut(usize, bool) -> bool,
) -> Vec<CycleEvent> {
    let mut positions = rustc_hash::FxHashMap::default();
    let mut bounds = rustc_hash::FxHashMap::default();
    for (i, &v) in order.iter().enumerate() {
        positions.insert(v, i);
        bounds.entry(ranks[v]).or_insert((i, i)).1 = i;
    }
    let mut events = Vec::new();
    let mut stack: Vec<_> = roots.iter().rev().map(|&r| (r, false)).collect();
    let mut pending = Vec::new();
    let mut seen = vec![false; order.len()];
    let mut at = 0;
    while let Some((v, exit)) = stack.pop() {
        let Some(&member) = positions.get(&v) else { continue };
        let rank = ranks[v];
        let (first, last) = bounds[&rank];
        if exit {
            assert_eq!(at, member, "module evaluation order changed");
            at += 1;
            if member == last {
                while pending.last().is_some_and(|&i| ranks[order[i]] == rank) {
                    events.push(CycleEvent::Commit { at, member: pending.pop().unwrap() });
                }
            }
        } else if !std::mem::replace(&mut seen[member], true) {
            if track(member, first != last) {
                events.push(CycleEvent::Enter { at, member });
                pending.push(member);
            }
            stack.push((v, true));
            stack.extend(edges[v].iter().rev().map(|&w| (w as usize, false)));
        }
    }
    assert_eq!(at, order.len());
    events
}

// An increasing edge in DFS postorder points back to an ancestor. That
// ancestor's hoisted functions can expose any later dependency in the span,
// even an acyclic sibling. For instance B calls A.read() while A imports B
// then C. C has not run yet, even if it imports nothing. Only take spans in
// one evaluation order at a time: separate lazy loads have no common order.
pub fn mark_exposed(edges: &[Vec<u32>], ranks: &[usize], order: &[usize], mut mark: impl FnMut(usize)) {
    let mut last = rustc_hash::FxHashMap::default();
    for (i, &v) in order.iter().enumerate() {
        last.insert(ranks[v], i);
    }
    let mut end = 0;
    for (i, &v) in order.iter().enumerate() {
        let until = last[&ranks[v]];
        if until > i { end = end.max(until + 1); }
        if i < end || edges[v].contains(&(v as u32)) { mark(v); }
    }
}

// Ranks cannot increase and then return along a path. Conversely, paths
// to and from one representative witness mutual reachability inside each
// rank. These two conditions exclude both splits and spurious merges.
fn valid(edges: &[Vec<u32>], ranks: &[usize]) -> bool {
    let n = edges.len();
    if ranks.len() != n || ranks.iter().any(|&r| r >= n) { return false; }
    let mut roots = vec![None; n];
    let mut reverse = vec![Vec::new(); n];
    for (u, row) in edges.iter().enumerate() {
        roots[ranks[u]] = Some(u);
        for &v in row {
            let v = v as usize;
            if ranks[u] > ranks[v] { return false; }
            reverse[v].push(u as u32);
        }
    }
    // Each pass touches every vertex and edge at most once across all ranks.
    let mut stack = Vec::new();
    for graph in [edges, reverse.as_slice()] {
        let mut seen = vec![false; n];
        for &root in roots.iter().flatten() {
            seen[root] = true;
            stack.push(root);
            while let Some(u) = stack.pop() {
                for &v in &graph[u] {
                    let v = v as usize;
                    if ranks[u] == ranks[v] && !seen[v] {
                        seen[v] = true;
                        stack.push(v);
                    }
                }
            }
        }
        if seen.contains(&false) { return false; }
    }
    true
}

pub fn read_ranks(reader: &mut impl BufRead, edges: &[Vec<u32>]) -> Result<Vec<usize>> {
    let bad = || Error::other("invalid module component certificate");
    let mut line = Vec::new();
    // Bound a bad helper's output before allocating or decoding its fields.
    let limit = 10 + edges.len() as u64 * 11;
    reader.take(limit).read_until(b'\n', &mut line)?;
    let line = std::str::from_utf8(&line).map_err(|_| bad())?.strip_suffix('\n').ok_or_else(bad)?;
    let mut parts = line.split(' ');
    if parts.next() != Some("TSN-SCC/1") { return Err(bad()); }
    let mut ranks = Vec::with_capacity(edges.len());
    for _ in edges {
        let part = parts.next().ok_or_else(bad)?;
        let rank: u32 = part.parse().map_err(|_| bad())?;
        if part != rank.to_string() { return Err(bad()); }
        ranks.push(rank as usize);
    }
    if parts.next().is_some() || !valid(edges, &ranks) { return Err(bad()); }
    Ok(ranks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accept_exactly_topologically_ranked_partitions() {
        for n in 1..=3usize {
            for bits in 0..1usize << (n * n) {
                let mut g = vec![vec![]; n];
                let mut reach = vec![vec![false; n]; n];
                for u in 0..n {
                    reach[u][u] = true;
                    for v in 0..n {
                        if bits & (1 << (u * n + v)) != 0 {
                            g[u].push(v as u32);
                            reach[u][v] = true;
                        }
                    }
                }
                for k in 0..n {
                    for u in 0..n {
                        for v in 0..n {
                            reach[u][v] = reach[u][v] || (reach[u][k] && reach[k][v]);
                        }
                    }
                }
                assert!(valid(&g, &native_ranks(&g)));
                for code in 0..n.pow(n as u32) {
                    let r: Vec<_> = (0..n).map(|i| (code / n.pow(i as u32)) % n).collect();
                    let expected = (0..n).all(|u| (0..n).all(|v| {
                        (!reach[u][v] || r[u] <= r[v]) && ((r[u] == r[v]) == (reach[u][v] && reach[v][u]))
                    }));
                    assert_eq!(valid(&g, &r), expected, "{g:?} {r:?}");
                }
            }
        }
    }

    #[test]
    fn pending_cycles_follow_reachability() {
        use CycleEvent::{Commit, Enter};
        // A failure can occur on entry (cached) or in a module body. At
        // either point exactly the already entered cyclic modules with a
        // path to the failing module must remember its failure.
        fn visit(u: usize, g: &[Vec<u32>], seen: &mut [bool; 4], trace: &mut Vec<(usize, bool)>) {
            if std::mem::replace(&mut seen[u], true) { return; }
            trace.push((u, false));
            for &v in &g[u] { visit(v as usize, g, seen, trace); }
            trace.push((u, true));
        }
        for bits in 0..1usize << 12 {
            let mut g = vec![vec![]; 4];
            let mut reach = [[false; 4]; 4];
            let mut bit = 1;
            for u in 0..4 {
                for v in 0..4 {
                    if u == v { continue; }
                    if bits & bit != 0 {
                        g[u].push(v as u32);
                        reach[u][v] = true;
                    }
                    bit <<= 1;
                }
            }
            for k in 0..4 {
                for u in 0..4 {
                    for v in 0..4 { reach[u][v] |= reach[u][k] && reach[k][v]; }
                }
            }
            let ranks = native_ranks(&g);
            for root in 0..4 {
                let mut trace = vec![];
                visit(root, &g, &mut [false; 4], &mut trace);
                let order: Vec<_> = trace.iter().filter_map(|&(u, body)| body.then_some(u)).collect();
                let mut events = evaluation_events(&g, &ranks, &order, &[root], |_, multi| multi).into_iter().peekable();
                let mut entered = [false; 4];
                let mut pending = [false; 4];
                let mut at = 0;
                for (u, body) in trace {
                    for v in 0..4 {
                        assert_eq!(pending[v], entered[v] && reach[v][v] && reach[v][u], "{g:?} {root} {u} {body}");
                    }
                    if !body {
                        entered[u] = true;
                        if reach[u][u] {
                            let member = order.iter().position(|&x| x == u).unwrap();
                            assert_eq!(events.next(), Some(Enter { at, member }));
                            pending[u] = true;
                        }
                        continue;
                    }
                    at += 1;
                    while let Some(&Commit { at: end, member }) = events.peek() {
                        if end != at { break; }
                        assert!(std::mem::take(&mut pending[order[member]]));
                        events.next();
                    }
                }
                assert!(events.next().is_none() && !pending.contains(&true));
            }
        }
    }

    #[test]
    fn reentry_in_a_forest_tracks_exactly_entered_dependencies() {
        use CycleEvent::{Commit, Enter};
        // Check sparse observation and multiple roots independently of
        // Tarjan: x is active at body u iff x was entered and reaches u.
        for bits in 0..512 {
            let g: Vec<Vec<u32>> = (0..3).map(|i| (0..3).filter(|j| bits & (1 << (3*i+j)) != 0).collect()).collect();
            let mut reach = [[false; 3]; 3];
            for i in 0..3 {
                reach[i][i] = true;
                for &j in &g[i] { reach[i][j as usize] = true; }
            }
            for k in 0..3 {
                for i in 0..3 {
                    for j in 0..3 { reach[i][j] |= reach[i][k] && reach[k][j]; }
                }
            }
            fn visit(g: &[Vec<u32>], i: usize, seen: &mut [bool; 3], steps: &mut Vec<(usize, [bool; 3])>) {
                if std::mem::replace(&mut seen[i], true) { return; }
                for &j in &g[i] { visit(g, j as usize, seen, steps); }
                steps.push((i, *seen));
            }
            let ranks = native_ranks(&g);
            for roots in [[0, 1, 2], [2, 1, 0], [1, 0, 1]] {
                let mut steps = vec![];
                let mut seen = [false; 3];
                for root in roots { visit(&g, root, &mut seen, &mut steps); }
                let order: Vec<_> = steps.iter().map(|s| s.0).collect();
                let full = evaluation_events(&g, &ranks, &order, &roots, |_, _| true);
                for mask in 0..8 {
                    let watch = |v: usize| mask & (1 << v) != 0;
                    let sparse = evaluation_events(&g, &ranks, &order, &roots, |i, _| watch(order[i]));
                    // Dropping unobserved events must preserve even the order
                    // among events at the same body boundary.
                    assert!(sparse.iter().eq(full.iter().filter(|&&e| {
                        let (Enter { member, .. } | Commit { member, .. }) = e;
                        watch(order[member])
                    })));
                    let mut events = sparse.into_iter().peekable();
                    let mut active = [false; 3];
                    for at in 0..=steps.len() {
                        while let Some(&event) = events.peek() {
                            let (pos, member, enter) = match event {
                                Enter { at, member } => (at, member, true),
                                Commit { at, member } => (at, member, false),
                            };
                            if pos != at { break; }
                            assert_ne!(std::mem::replace(&mut active[order[member]], enter), enter);
                            events.next();
                        }
                        if let Some(&(u, entered)) = steps.get(at) {
                            for x in 0..3 { assert_eq!(active[x], watch(x) && entered[x] && reach[x][u]); }
                        }
                    }
                    assert!(events.next().is_none() && !active.contains(&true));
                }
            }
        }
    }

    #[test]
    fn exposed_sibling_and_independent_plans() {
        let g = vec![vec![], vec![3], vec![], vec![1, 2], vec![4], vec![]];
        let r = native_ranks(&g);
        let mut got = vec![];
        mark_exposed(&g, &r, &[0, 1, 2, 3], |v| got.push(v));
        mark_exposed(&g, &r, &[4, 5], |v| got.push(v));
        assert_eq!(got, [1, 2, 3, 4]);
    }

    #[test]
    fn certificate_framing() {
        let g = [vec![1], vec![]];
        assert_eq!(read_ranks(&mut &b"TSN-SCC/1 0 1\n"[..], &g).unwrap(), [0, 1]);
        assert!(read_ranks(&mut &b"TSN-SCC/1\n"[..], &[]).unwrap().is_empty());
        for body in ["0 1", "0 1 1\n", "0\n", "0 2\n", "1 0\n", "0 0\n", "00 1\n", "0 +1\n", "0 1\r\n"] {
            assert!(read_ranks(&mut format!("TSN-SCC/1 {body}").as_bytes(), &g).is_err());
        }
    }

    // Independent oracle: a nonempty walk from the same or an earlier
    // vertex can reach this binding before the module finishes. Check
    // the actual span scan against reachability on all small DFS forests.
    #[test]
    fn early_reads_follow_postorder_reachability() {
        fn visit(u: usize, g: &[Vec<u32>], seen: &mut [bool], out: &mut Vec<usize>) {
            if std::mem::replace(&mut seen[u], true) { return; }
            for &v in &g[u] { visit(v as usize, g, seen, out); }
            out.push(u);
        }
        for n in 0..=4usize {
            for bits in 0..1usize << (n * n) {
                let mut g = vec![vec![]; n];
                let mut reach = [[false; 4]; 4];
                for u in 0..n {
                    for v in 0..n {
                        if bits & (1 << (u * n + v)) != 0 {
                            g[u].push(v as u32);
                            reach[u][v] = true;
                        }
                    }
                }
                for k in 0..n {
                    for u in 0..n {
                        for v in 0..n {
                            reach[u][v] |= reach[u][k] && reach[k][v];
                        }
                    }
                }
                let mut order = vec![];
                let mut seen = [false; 4];
                for u in 0..n { visit(u, &g, &mut seen, &mut order); }
                let mut marked = [false; 4];
                let ranks = native_ranks(&g);
                assert!(valid(&g, &ranks));
                mark_exposed(&g, &ranks, &order, |v| marked[v] = true);
                for (i, &v) in order.iter().enumerate() {
                    let expected = order[..=i].iter().any(|&u| reach[u][v]);
                    assert_eq!(marked[v], expected, "{g:?} {order:?} {v}");
                }
            }
        }
    }
}
