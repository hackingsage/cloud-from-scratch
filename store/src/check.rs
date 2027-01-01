//! Walks through everything, and says what's wrong. For the tests, and for whoever doesn't trust a file.

use crate::error::Error;
use crate::node::{self, Node, Value};
use crate::page::PageNo;
use crate::store::{View, next_free};
use crate::tree::{FULL, Pages};

#[derive(Debug, Default)]
pub struct Found {
    pub keys: u64,
    /// 1: there's only a leaf.
    pub depth: u32,
    /// Every page that's used, also by long values
    pub pages: Vec<PageNo>,
}

/// In both cases, something is wrong: the page, or what's in it.
fn damaged(e: Error) -> String {
    e.to_string()
}

pub fn tree(pages: &impl Pages, root: PageNo) -> Result<Found, String> {
    let mut found = Found::default();
    walk(pages, root, None, None, 1, &mut found)?;
    Ok(found)
}

// ANCHOR: walk
/// All keys in this page and below must be from `low` on, and before `high`.
fn walk(
    pages: &impl Pages,
    no: PageNo,
    low: Option<&[u8]>,
    high: Option<&[u8]>,
    depth: u32,
    found: &mut Found,
) -> Result<(), String> {
    found.pages.push(no);
    if depth > 32 {
        return Err(format!("page {} is too deep", no.0));
    }
    let page = pages.page(no).map_err(damaged)?;
    let node = Node::read(&page, no).map_err(damaged)?;
    node.cells().map_err(damaged)?; // also finds entries that lie over each other
    let keys = (0..node.count).map(|i| node.key(i)).collect::<Result<Vec<_>, _>>().map_err(damaged)?;
    if !keys.is_sorted_by(|a, b| a < b) {
        return Err(format!("page {}: the keys aren't in order", no.0));
    }
    if low.zip(keys.first()).is_some_and(|(low, k)| *k < low)
        || high.zip(keys.last()).is_some_and(|(h, k)| *k >= h)
    {
        return Err(format!("page {} has keys that belong somewhere else", no.0));
    }
    if !node.leaf {
        for i in 0..=node.count {
            let low = i.checked_sub(1).map(|i| keys[i]).or(low);
            let high = keys.get(i).copied().or(high);
            walk(pages, node.child(i).map_err(damaged)?, low, high, depth + 1, found)?;
        }
        return Ok(());
    }
    if found.depth != 0 && found.depth != depth {
        return Err(format!("page {}: the leaves aren't equally deep", no.0));
    }
    if node.count == 0 && depth > 1 {
        return Err(format!("page {} is empty", no.0));
    }
    found.depth = depth;
    found.keys += node.count as u64;
    for i in 0..node.count {
        if let Value::Long { first, length } = node.value(i).map_err(damaged)? {
            let (mut no, mut left) = (first, length);
            while left > 0 {
                let page = pages.page(no).map_err(damaged)?;
                let (data, next) = node::read_piece(&page, no, left.min(FULL)).map_err(damaged)?;
                found.pages.push(no);
                left -= data.len();
                no = next;
            }
        }
    }
    Ok(())
}
// ANCHOR_END: walk

/// The whole store: the tree, and every page is used exactly once, by the tree, by a long value, or as a free page.
pub fn store(view: &View) -> Result<Found, String> {
    let found = tree(view, view.head.root)?;
    if found.keys != view.len() {
        return Err(format!("{} keys, but there should be {}", found.keys, view.len()));
    }
    let mut used = vec![false; view.head.total as usize];
    used[0] = true;
    let mut mark = |no: PageNo| match used.get_mut(no.0 as usize) {
        Some(used) if !*used => {
            *used = true;
            Ok(())
        }
        _ => Err(format!("page {} is used twice, or isn't there", no.0)),
    };
    found.pages.iter().try_for_each(|no| mark(*no))?;
    let mut free = view.head.free;
    while free != PageNo(0) {
        mark(free)?;
        free = next_free(&*view.page(free).map_err(damaged)?, free).map_err(damaged)?;
    }
    match used.iter().position(|used| !used) {
        Some(no) => Err(format!("nobody uses page {no}, and it isn't free")),
        None => Ok(found),
    }
}
