use roxmltree::Node;

#[must_use]
pub fn path<'a, 'input>(node: Node<'a, 'input>, steps: &[&str]) -> Option<Node<'a, 'input>> {
    steps.iter().try_fold(node, |current, step| {
        current
            .children()
            .find(|child| child.tag_name().name() == *step)
    })
}

#[must_use]
pub fn text_at(node: Node, steps: &[&str]) -> String {
    path(node, steps)
        .and_then(|found| found.text())
        .unwrap_or_default()
        .trim()
        .to_owned()
}

#[must_use]
pub fn first<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    node.descendants()
        .find(|found| found.tag_name().name() == name)
        .and_then(|found| found.text())
}
