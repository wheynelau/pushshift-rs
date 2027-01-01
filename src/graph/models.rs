use serde::Deserialize;
use std::borrow::Cow;

#[derive(Clone, Debug, PartialEq)]
pub struct SubmissionMeta {
    pub title: String,
    pub subreddit: String,
    /// Empty when author is empty, "[deleted]", or "[removed]".
    pub author: String,
    pub permalink: Option<String>,
    pub created_utc: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NodeData {
    /// Trimmed selftext (empty if omitted/deleted/removed) or trimmed comment body.
    pub text: String,
    pub score: i64,
    pub is_op: bool,
    pub meta: Option<Box<SubmissionMeta>>,
}

#[derive(Deserialize)]
pub struct Thread<'a> {
    #[serde(borrow)]
    pub name: Cow<'a, str>,
    #[serde(borrow)]
    pub title: Cow<'a, str>,
    #[serde(borrow, default)]
    pub selftext: Cow<'a, str>,
    #[serde(borrow, default)]
    pub author: Cow<'a, str>,
    pub score: i64,
    pub num_comments: u64,
    #[serde(borrow)]
    pub subreddit: Cow<'a, str>,
    #[serde(borrow)]
    pub permalink: Cow<'a, str>,
    pub created_utc: u64,
}

#[derive(Deserialize)]
pub struct Comment<'a> {
    #[serde(borrow)]
    pub name: Cow<'a, str>,
    #[serde(borrow)]
    pub body: Cow<'a, str>,
    #[serde(borrow, default)]
    pub author: Cow<'a, str>,
    #[serde(borrow)]
    pub parent_id: Cow<'a, str>,
    pub score: i64,
}
