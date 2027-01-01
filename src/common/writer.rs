use anyhow::{Context, Result};
use fileutils::CompressionConfig;
use serde::{Deserialize, Serialize};
use std::io::{BufWriter, Write};
use std::path::Path;

use crate::cli::CompressionArgs;

const IO_BUF_CAPACITY: usize = 256 * 1024;

#[derive(Serialize, Deserialize)]
pub struct JsonEntry {
    pub raw_content: String,
    pub length: usize,
    pub subreddit: String,
    pub permalink: Option<String>,
    pub created_utc: Option<u64>,
}

#[derive(Serialize)]
pub struct JsonEntryRef<'a> {
    pub raw_content: &'a str,
    pub length: usize,
    pub subreddit: &'a str,
    pub permalink: Option<&'a str>,
    pub created_utc: Option<u64>,
}

pub fn setup_writer<P: AsRef<Path>>(
    filename: P,
    args: &CompressionArgs,
) -> Result<Box<dyn Write>> {
    let path = filename.as_ref();
    let config = CompressionConfig::new(args.level, args.workers);
    let inner = fileutils::write::setup_writer(path, Some(&config))
        .with_context(|| format!("Failed to create output file: {}", path.display()))?;
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zst"))
    {
        // fileutils returns an unbuffered zstd AutoFinishEncoder; buffer writes
        // so serde_json::to_writer does not trigger tiny FFI calls per token.
        Ok(Box::new(BufWriter::with_capacity(IO_BUF_CAPACITY, inner)))
    } else {
        // fileutils already wraps non-zst outputs in BufWriter.
        Ok(inner)
    }
}
