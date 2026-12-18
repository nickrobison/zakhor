/// A scored document returned by semantic or lexical search.
#[derive(Debug, Clone)]
pub struct ScoredDoc {
    pub id: String,
    pub score: f64,
    pub text: String,
    /// The document type (`observation`/`decision`) when the index that
    /// produced the hit carries it; semantic hits cannot know it directly and
    /// are enriched by the fusion layer.
    pub kind: Option<String>,
}
