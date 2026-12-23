//! The lines that connect commits in a history: which lane each commit is in and where its lines go.

use crate::Commit;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GraphRow {
    pub lane: usize,
    /// The commit's color, which its lane keeps while a line runs in it.
    pub color: usize,
    /// Lines from this row to the next one.
    pub links: Vec<Link>,
    /// Whether a line comes in from the row above.
    pub has_child: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Link {
    pub from: usize,
    pub to: usize,
    pub color: usize,
}

struct Lane<'a> {
    /// The commit the lane's line leads to.
    next: &'a str,
    color: usize,
}

/// Lays commits out in lanes, in the order the log has them, children before parents.
pub fn graph(commits: &[Commit]) -> Vec<GraphRow> {
    let mut lanes: Vec<Option<Lane>> = Vec::new();
    let mut colors = 0;
    commits
        .iter()
        .map(|commit| {
            let waiting = |lane: &Option<Lane>| lane.as_ref().is_some_and(|lane| lane.next == commit.hash);
            let own = lanes.iter().position(waiting);
            let has_child = own.is_some();
            let lane = own.unwrap_or_else(|| free(&mut lanes));
            let color = match &lanes[lane] {
                Some(taken) => taken.color,
                None => next_color(&mut colors),
            };
            // Every line that led here ends here.
            lanes.iter_mut().filter(|lane| waiting(lane)).for_each(|lane| *lane = None);
            let through: Vec<(usize, usize)> =
                lanes.iter().enumerate().filter_map(|(at, lane)| Some((at, lane.as_ref()?.color))).collect();

            let mut links: Vec<Link> =
                through.into_iter().map(|(at, color)| Link { from: at, to: at, color }).collect();
            for (index, parent) in commit.parents.iter().enumerate() {
                let joined = lanes.iter().position(|lane| lane.as_ref().is_some_and(|lane| lane.next == parent));
                let to = match joined {
                    Some(joined) => joined,
                    None if index == 0 => {
                        lanes[lane] = Some(Lane { next: parent, color });
                        lane
                    }
                    None => {
                        let added = free(&mut lanes);
                        lanes[added] = Some(Lane { next: parent, color: next_color(&mut colors) });
                        added
                    }
                };
                let color = if index == 0 { color } else { lanes[to].as_ref().map_or(color, |lane| lane.color) };
                links.push(Link { from: lane, to, color });
            }
            while matches!(lanes.last(), Some(None)) {
                lanes.pop();
            }
            GraphRow { lane, color, links, has_child }
        })
        .collect()
}

fn free(lanes: &mut Vec<Option<Lane>>) -> usize {
    lanes.iter().position(Option::is_none).unwrap_or_else(|| {
        lanes.push(None);
        lanes.len() - 1
    })
}

fn next_color(colors: &mut usize) -> usize {
    *colors += 1;
    *colors - 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(hash: &str, parents: &[&str]) -> Commit {
        Commit {
            hash: hash.into(),
            parents: parents.iter().map(|&parent| parent.into()).collect(),
            author: String::new(),
            email: String::new(),
            time: 0,
            refs: Vec::new(),
            subject: String::new(),
        }
    }

    #[test]
    fn a_merged_branch_leaves_its_lane_and_comes_back() {
        // m merges b into a; both come from r.
        let rows = graph(&[commit("m", &["a", "b"]), commit("a", &["r"]), commit("b", &["r"]), commit("r", &[])]);
        let lanes: Vec<usize> = rows.iter().map(|row| row.lane).collect();
        assert_eq!(lanes, [0, 0, 1, 0]);
        assert_eq!(rows[0].links.iter().map(|link| (link.from, link.to)).collect::<Vec<_>>(), [(0, 0), (0, 1)]);
        assert_eq!(rows[2].links.iter().map(|link| (link.from, link.to)).collect::<Vec<_>>(), [(0, 0), (1, 0)]);
        assert!(rows[3].links.is_empty());
        assert_ne!(rows[0].color, rows[2].color);
    }
}
