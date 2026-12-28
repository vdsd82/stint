//! The node record: links and a kind, nothing else.

/// What a node is. The numeric values are not the DOM `nodeType` values.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[repr(u8)]
pub enum NodeKind {
    Document,
    DocumentType,
    Element,
    Text,
    Comment,
    Fragment,
    ProcessingInstruction,
}

impl NodeKind {
    /// The DOM `Node.prototype.nodeType` constant.
    #[inline]
    pub fn node_type(self) -> u8 {
        match self {
            NodeKind::Element => 1,
            NodeKind::Text => 3,
            NodeKind::ProcessingInstruction => 7,
            NodeKind::Comment => 8,
            NodeKind::Document => 9,
            NodeKind::DocumentType => 10,
            NodeKind::Fragment => 11,
        }
    }

    /// The DOM `Node.prototype.nodeName` for nodes whose name is not their
    /// tag name.
    pub fn default_node_name(self) -> &'static str {
        match self {
            NodeKind::Document => "#document",
            NodeKind::Text => "#text",
            NodeKind::Comment => "#comment",
            NodeKind::Fragment => "#document-fragment",
            NodeKind::DocumentType | NodeKind::Element | NodeKind::ProcessingInstruction => "",
        }
    }

    #[inline]
    pub fn is_character_data(self) -> bool {
        matches!(
            self,
            NodeKind::Text | NodeKind::Comment | NodeKind::ProcessingInstruction
        )
    }
}

/// One node: 28 bytes. Siblings are a doubly linked list and the parent keeps
/// first and last, so append, prepend and `lastChild` are all O(1).
#[derive(Clone, Copy)]
pub struct Node {
    pub kind: NodeKind,
    pub parent: u32,
    pub first_child: u32,
    pub last_child: u32,
    pub next_sibling: u32,
    pub prev_sibling: u32,
    /// Index into the kind-specific store (`elements`, `strings`, ...).
    pub data: u32,
}

impl Node {
    pub fn new(kind: NodeKind, data: u32) -> Self {
        Self {
            kind,
            parent: crate::arena::NULL,
            first_child: crate::arena::NULL,
            last_child: crate::arena::NULL,
            next_sibling: crate::arena::NULL,
            prev_sibling: crate::arena::NULL,
            data,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_is_compact() {
        assert_eq!(std::mem::size_of::<Node>(), 28);
        assert_eq!(std::mem::size_of::<super::NodeKind>(), 1);
    }
}
