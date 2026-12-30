//! Read one Post tree under the CLI workspace lock. Never persist derived roots.
use anyhow::{ensure, Context, Result};
use serde::Serialize;
use std::collections::BTreeSet;
use yapsb::{domain::Post, SB};

#[derive(Serialize)]
pub struct Thread {
    root: i64,
    posts: Vec<Node>,
}

#[derive(Serialize)]
struct Node {
    id: i64,
    reply_to: Option<i64>,
    depth: usize,
}

fn parent(sb: &SB<'_>, id: i64) -> Result<Option<i64>> {
    let post = sb
        .read::<Post>(id)
        .with_context(|| format!("expected Post #{id}"))?;
    post.reply_to
        .map(|link| Ok(i64::try_from(link.id().context("unbound reply")?)?))
        .transpose()
}

pub fn load(sb: &SB<'_>, id: i64) -> Result<Thread> {
    let mut root = id;
    let mut seen = BTreeSet::new();
    while let Some(up) = parent(sb, root)? {
        ensure!(seen.insert(root), "cyclic Post.reply_to");
        root = up;
    }
    // Only the typed reply edge counts, not a Markdown mention of this Post.
    let mut posts = vec![Node {
        id: root,
        reply_to: None,
        depth: 0,
    }];
    let mut cursor = 0;
    while cursor < posts.len() {
        let parent_id = posts[cursor].id;
        let depth = posts[cursor].depth + 1;
        for child in sb.backlinks(parent_id)? {
            if parent(sb, child)? == Some(parent_id) {
                posts.push(Node {
                    id: child,
                    reply_to: Some(parent_id),
                    depth,
                });
            }
        }
        cursor += 1;
    }
    Ok(Thread { root, posts })
}
