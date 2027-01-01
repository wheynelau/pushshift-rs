use ahash::AHashMap;
use anyhow::Result;
use indicatif::{ProgressBar, ProgressStyle};
use std::fmt::Write as _;
use std::io::Write;
use std::path::PathBuf;

use super::models::NodeData;
use crate::cli::CompressionArgs;
use crate::common::writer::{JsonEntryRef, setup_writer};

#[derive(Default)]
pub struct ThreadGraph {
    nodes: Vec<NodeData>,
    edges: Vec<(u32, u32)>,
    root_of: Vec<u32>,
    node_map: AHashMap<u64, u32>,
    fallback_map: AHashMap<String, u32>,
    threads: Vec<u32>,
}

/// Encodes Reddit fullname IDs ("t1_<base36>" / "t3_<base36>") into a compact u64.
/// Returns None for non-standard IDs, which fall back to `fallback_map`.
#[inline]
fn parse_reddit_id(id: &str) -> Option<u64> {
    let bytes = id.as_bytes();
    if bytes.len() < 4 || bytes[0] != b't' || bytes[2] != b'_' {
        return None;
    }
    let kind: u64 = match bytes[1] {
        b'1' => 1,
        b'3' => 3,
        _ => return None,
    };
    let num = u64::from_str_radix(&id[3..], 36).ok()?;
    if num >= (1u64 << 60) {
        return None;
    }
    Some((kind << 60) | num)
}

/// Formats a Unix timestamp (seconds) as UTC `YYYY-MM-DD` using Howard Hinnant's
/// civil_from_days algorithm (no external crate required).
#[inline]
fn format_utc_date(timestamp: u64, out: &mut String) {
    let z = (timestamp / 86_400) as i64 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    let y = if m <= 2 { y + 1 } else { y };
    let _ = write!(out, "{y:04}-{m:02}-{d:02}");
}

impl ThreadGraph {
    pub fn new() -> Self {
        Self::default()
    }

    #[inline]
    pub fn get_node(&self, id: &str) -> Option<u32> {
        if let Some(key) = parse_reddit_id(id) {
            self.node_map.get(&key).copied()
        } else {
            self.fallback_map.get(id).copied()
        }
    }

    pub fn add_submission(&mut self, id: &str, data: NodeData) -> u32 {
        if let Some(idx) = self.get_node(id) {
            self.nodes[idx as usize] = data;
            return idx;
        }
        let idx = self.nodes.len() as u32;
        self.nodes.push(data);
        self.root_of.push(idx);
        if let Some(key) = parse_reddit_id(id) {
            self.node_map.insert(key, idx);
        } else {
            self.fallback_map.insert(id.to_string(), idx);
        }
        self.threads.push(idx);
        idx
    }

    /// Inserts a comment node connected to `parent_idx` only if `id` is not already present.
    /// Keeping each node's first parent guarantees a cycle-free forest.
    pub fn add_child(
        &mut self,
        parent_idx: u32,
        id: &str,
        body: String,
        score: i64,
        author: &str,
    ) -> Option<u32> {
        if self.get_node(id).is_some() {
            return None;
        }
        let root_idx = self.root_of[parent_idx as usize];
        let is_op = self.nodes[root_idx as usize]
            .meta
            .as_deref()
            .is_some_and(|m| !m.author.is_empty() && author == m.author);

        let idx = self.nodes.len() as u32;
        self.nodes.push(NodeData {
            text: body,
            score,
            is_op,
            meta: None,
        });
        self.root_of.push(root_idx);
        if let Some(key) = parse_reddit_id(id) {
            self.node_map.insert(key, idx);
        } else {
            self.fallback_map.insert(id.to_string(), idx);
        }
        self.edges.push((parent_idx, idx));
        Some(idx)
    }

    fn build_csr(&mut self) -> (Vec<u32>, Vec<u32>) {
        // Free ingestion maps before building CSR and traversing.
        self.node_map = AHashMap::new();
        self.fallback_map = AHashMap::new();
        self.root_of = Vec::new();

        let mut edges = std::mem::take(&mut self.edges);
        edges.sort_unstable_by(|&(p1, c1), &(p2, c2)| {
            p1.cmp(&p2)
                .then_with(|| self.nodes[c2 as usize].score.cmp(&self.nodes[c1 as usize].score))
                .then_with(|| c1.cmp(&c2))
        });

        let n = self.nodes.len();
        let mut offsets = vec![0u32; n + 1];
        for &(parent, _) in &edges {
            offsets[parent as usize + 1] += 1;
        }
        for i in 0..n {
            offsets[i + 1] += offsets[i];
        }
        let children: Vec<u32> = edges.into_iter().map(|(_, child)| child).collect();
        (offsets, children)
    }

    #[inline]
    fn format_thread(
        nodes: &[NodeData],
        offsets: &[u32],
        children: &[u32],
        start: u32,
        buf: &mut String,
        stack: &mut Vec<(u32, u32)>,
    ) -> bool {
        let top_start = offsets[start as usize] as usize;
        let top_end = offsets[start as usize + 1] as usize;
        let top_children = &children[top_start..top_end];
        if top_children.is_empty() {
            return false;
        }

        let root = &nodes[start as usize];
        let meta = root.meta.as_deref().expect("root node must have metadata");

        buf.clear();
        let _ = write!(
            buf,
            "# r/{} \u{2014} {} (",
            meta.subreddit, meta.title
        );
        format_utc_date(meta.created_utc, buf);
        let _ = write!(buf, ", score {})", root.score);

        if !root.text.is_empty() {
            buf.push_str("\n[OP]: ");
            buf.push_str(&root.text);
        }

        stack.clear();
        for &child in top_children.iter().rev() {
            stack.push((child, 0));
        }

        let mut comment_num = 0u32;
        while let Some((node_idx, parent_num)) = stack.pop() {
            comment_num += 1;
            let node = &nodes[node_idx as usize];
            if parent_num == 0 {
                let _ = write!(buf, "\n\n[#{comment_num} | score {} | reply to OP", node.score);
            } else {
                let _ = write!(
                    buf,
                    "\n\n[#{comment_num} | score {} | reply to #{parent_num}",
                    node.score
                );
            }
            if node.is_op {
                buf.push_str(" | OP");
            }
            buf.push_str("]:\n");
            buf.push_str(&node.text);

            let c_start = offsets[node_idx as usize] as usize;
            let c_end = offsets[node_idx as usize + 1] as usize;
            for &child in children[c_start..c_end].iter().rev() {
                stack.push((child, comment_num));
            }
        }

        true
    }

    pub fn traverse(&mut self, output: PathBuf, args: &CompressionArgs) -> Result<()> {
        let mut writer = setup_writer(output, args)?;

        let pb = ProgressBar::new(self.threads.len() as u64);
        pb.set_style(
            ProgressStyle::with_template(
                "[{elapsed_precise}] {bar:40.cyan/blue} {pos:>7}/{len:7} {msg}",
            )
            .unwrap()
            .progress_chars("##-"),
        );
        pb.set_message("Traversing...");

        let (offsets, children) = self.build_csr();
        let mut buf = String::with_capacity(16 * 1024);
        let mut stack: Vec<(u32, u32)> = Vec::with_capacity(64);

        for &start in &self.threads {
            if Self::format_thread(&self.nodes, &offsets, &children, start, &mut buf, &mut stack) {
                let meta = self.nodes[start as usize]
                    .meta
                    .as_deref()
                    .expect("root node must have metadata");
                let entry = JsonEntryRef {
                    raw_content: &buf,
                    length: buf.len(),
                    subreddit: &meta.subreddit,
                    permalink: meta.permalink.as_deref(),
                    created_utc: Some(meta.created_utc),
                };
                serde_json::to_writer(&mut *writer, &entry)?;
                writer.write_all(b"\n")?;
            }
            pb.inc(1);
        }

        writer.flush()?;
        pb.finish_with_message("Completed!");
        Ok(())
    }

    #[allow(dead_code)]
    pub fn show_threads(&self) {
        for node in &self.nodes {
            println!("{node:?}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::models::SubmissionMeta;

    #[test]
    fn test_parse_reddit_id() {
        assert!(parse_reddit_id("t3_1abc2d").is_some());
        assert!(parse_reddit_id("t1_xyz123").is_some());
        assert_ne!(parse_reddit_id("t1_100"), parse_reddit_id("t3_100"));
        assert!(parse_reddit_id("A").is_none());
        assert!(parse_reddit_id("t2_abc").is_none());
    }

    #[test]
    fn test_format_utc_date() {
        let mut s = String::new();
        format_utc_date(0, &mut s);
        assert_eq!(s, "1970-01-01");

        s.clear();
        format_utc_date(1_794_441_600, &mut s);
        assert_eq!(s, "2026-11-12");
    }

    #[test]
    fn test_tree_format_qwen4_example() {
        let mut graph = ThreadGraph::new();
        let root = graph.add_submission(
            "t3_root",
            NodeData {
                text: "Has anyone tried Qwen4-35B-A3B-FP8 on a single 48GB card?".to_string(),
                score: 342,
                is_op: false,
                meta: Some(Box::new(SubmissionMeta {
                    title: "Running Qwen4 on 48GB GPUs".to_string(),
                    subreddit: "LocalLLaMA".to_string(),
                    author: "alice".to_string(),
                    permalink: Some("/r/LocalLLaMA/comments/root/".to_string()),
                    created_utc: 1_794_441_600, // 2026-11-12
                })),
            },
        );
        // Add lower-scored reply first to verify score-descending ordering.
        graph
            .add_child(
                root,
                "t1_c4",
                "If you also want Qwen3-Embedding-8B, put it on a second GPU.".to_string(),
                88,
                "dave",
            )
            .unwrap();
        let c1 = graph
            .add_child(
                root,
                "t1_c1",
                "Yes, weights take ~40GB VRAM and ~20GB host RAM for PLE.\nMake sure you pass `--kv-cache-dtype nvfp4`.".to_string(),
                120,
                "bob",
            )
            .unwrap();
        let c2 = graph
            .add_child(
                c1,
                "t1_c2",
                "Thanks! Did you need CUDA 13.2 for that?".to_string(),
                45,
                "alice",
            )
            .unwrap();
        graph
            .add_child(
                c2,
                "t1_c3",
                "Yes, CUDA 13.2 + latest vLLM worked out of the box.".to_string(),
                62,
                "bob",
            )
            .unwrap();

        let (offsets, children) = graph.build_csr();
        let mut buf = String::new();
        let mut stack = Vec::new();
        assert!(ThreadGraph::format_thread(
            &graph.nodes,
            &offsets,
            &children,
            root,
            &mut buf,
            &mut stack
        ));

        let expected = "\
# r/LocalLLaMA \u{2014} Running Qwen4 on 48GB GPUs (2026-11-12, score 342)
[OP]: Has anyone tried Qwen4-35B-A3B-FP8 on a single 48GB card?

[#1 | score 120 | reply to OP]:
Yes, weights take ~40GB VRAM and ~20GB host RAM for PLE.
Make sure you pass `--kv-cache-dtype nvfp4`.

[#2 | score 45 | reply to #1 | OP]:
Thanks! Did you need CUDA 13.2 for that?

[#3 | score 62 | reply to #2]:
Yes, CUDA 13.2 + latest vLLM worked out of the box.

[#4 | score 88 | reply to OP]:
If you also want Qwen3-Embedding-8B, put it on a second GPU.";
        assert_eq!(buf, expected);
    }

    #[test]
    fn test_title_only_post_omits_op_line() {
        let mut graph = ThreadGraph::new();
        let root = graph.add_submission(
            "t3_titleonly",
            NodeData {
                text: String::new(),
                score: 10,
                is_op: false,
                meta: Some(Box::new(SubmissionMeta {
                    title: "What is your favorite book?".to_string(),
                    subreddit: "AskReddit".to_string(),
                    author: "bob".to_string(),
                    permalink: None,
                    created_utc: 1_794_441_600,
                })),
            },
        );
        graph
            .add_child(root, "t1_r1", "Dune is a classic sci-fi novel.".to_string(), 5, "carol")
            .unwrap();

        let (offsets, children) = graph.build_csr();
        let mut buf = String::new();
        let mut stack = Vec::new();
        assert!(ThreadGraph::format_thread(
            &graph.nodes,
            &offsets,
            &children,
            root,
            &mut buf,
            &mut stack
        ));
        assert!(!buf.contains("[OP]:"));
        assert!(buf.starts_with("# r/AskReddit \u{2014} What is your favorite book? (2026-11-12, score 10)\n\n[#1 | score 5 | reply to OP]:\n"));
    }
}
