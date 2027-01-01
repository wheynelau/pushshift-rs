use super::models::{Comment, NodeData, SubmissionMeta, Thread};
use crate::cli::ProcessArgs;
use anyhow::{Context, Result};
use fileutils::read::setup_reader;
use indicatif::{ProgressBar, ProgressStyle};

#[inline]
fn is_valid_comment_body(body: &str) -> bool {
    body.len() >= 10 && body != "[deleted]" && body != "[removed]"
}

#[inline]
fn normalize_optional_field(s: &str) -> &str {
    let trimmed = s.trim();
    if trimmed.is_empty() || trimmed == "[deleted]" || trimmed == "[removed]" {
        ""
    } else {
        trimmed
    }
}

pub fn run_process(args: ProcessArgs) -> Result<()> {
    let mut thread_graph = super::threadgraph::ThreadGraph::new();
    let mut line = String::with_capacity(4096);

    let pb = ProgressBar::no_length();
    pb.set_style(
        ProgressStyle::with_template("[{elapsed_precise}] {bytes} ({bytes_per_sec}) {msg}")
            .expect("Failed to set progress style"),
    );
    let mut file_count = 0u32;
    for path in args.submissions {
        let mut reader = setup_reader(&path, Some(&pb))
            .with_context(|| format!("Failed to open input file: {}", path.display()))?;
        loop {
            line.clear();
            if reader.read_line(&mut line)? == 0 {
                break;
            }
            if let Ok(thread) = serde_json::from_str::<Thread<'_>>(&line)
                && thread.num_comments > 0
            {
                let title = thread.title.trim();
                if title.is_empty() {
                    continue;
                }
                let selftext = normalize_optional_field(&thread.selftext);
                let author = normalize_optional_field(&thread.author);
                let data = NodeData {
                    text: selftext.to_owned(),
                    score: thread.score,
                    is_op: false,
                    meta: Some(Box::new(SubmissionMeta {
                        title: title.to_owned(),
                        subreddit: thread.subreddit.into_owned(),
                        author: author.to_owned(),
                        permalink: Some(thread.permalink.into_owned()),
                        created_utc: thread.created_utc,
                    })),
                };
                thread_graph.add_submission(&thread.name, data);
            }
        }
        file_count += 1;
    }
    pb.finish_with_message(format!("Completed {file_count} submissions file"));

    let pb = ProgressBar::no_length();
    pb.set_style(
        ProgressStyle::with_template("[{elapsed_precise}] {bytes} ({bytes_per_sec}) {msg}")
            .expect("Failed to set progress style"),
    );
    file_count = 0;
    for path in args.comments {
        let mut reader = setup_reader(&path, Some(&pb))
            .with_context(|| format!("Failed to open input file: {}", path.display()))?;
        loop {
            line.clear();
            if reader.read_line(&mut line)? == 0 {
                break;
            }
            if let Ok(comment) = serde_json::from_str::<Comment<'_>>(&line) {
                let body = comment.body.trim();
                if is_valid_comment_body(body)
                    && let Some(parent_idx) = thread_graph.get_node(&comment.parent_id)
                {
                    thread_graph.add_child(
                        parent_idx,
                        &comment.name,
                        body.to_owned(),
                        comment.score,
                        &comment.author,
                    );
                }
            }
        }
        file_count += 1;
    }
    pb.finish_with_message(format!("Completed {file_count} comments file"));

    thread_graph.traverse(args.output, &args.compression)?;
    Ok(())
}
