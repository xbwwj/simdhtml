use std::ops::Range;

/// One selected item.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MatchRecord {
    pub node: u32,
    pub kind: MatchKind,
    pub span: Range<u32>,
    pub outer_end: u32,
    pub attr: Option<Range<u32>>,
}

/// What a match record refers to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MatchKind {
    Element,
    Text,
    Attr,
}
