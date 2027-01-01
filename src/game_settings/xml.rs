//! Shared lossless XML field matching for Rockstar and Elden Ring settings.
use roxmltree::Node;
use std::ops::Range;

pub(super) fn unique<'d, 's>(parent: Node<'d, 's>, name: &str) -> Option<Node<'d, 's>> {
    let mut found = parent
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == name);
    let node = found.next()?;
    (found.next().is_none() && node.tag_name().namespace().is_none()).then_some(node)
}

pub(super) fn location(
    parent: Node<'_, '_>,
    tag: &str,
    level: bool,
    text: &str,
) -> Option<Range<usize>> {
    let field = unique(parent, tag)?;
    let (raw, range) = if level {
        let child = field.first_child()?;
        if !child.is_text() || child.next_sibling().is_some() || field.attributes().len() != 0 {
            return None;
        }
        (child.text()?, child.range())
    } else {
        if field.has_children() || field.attributes().len() != 1 {
            return None;
        }
        let attr = field.attribute_node("value")?;
        if attr.namespace().is_some() {
            return None;
        }
        (attr.value(), attr.range_value())
    };
    // Escaped entities and CDATA have decoded contents differing from the
    // byte range. Decline these instead of guessing the replacement span.
    (text.get(range.clone())? == raw).then_some(range)
}
