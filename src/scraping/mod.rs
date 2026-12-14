#[cfg(test)]
mod tests;

fn visible(fragment: &str) -> String {
    let mut text = String::new();
    let mut inside = false;
    for character in fragment.chars() {
        match character {
            '<' => inside = true,
            '>' => inside = false,
            other if !inside => text.push(other),
            _ => {}
        }
    }
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[must_use]
pub fn cells(html: &str) -> Vec<String> {
    html.split("<td")
        .skip(1)
        .filter_map(|cell| {
            cell.split_once('>')
                .map(|(_, rest)| visible(rest.split("</td>").next().unwrap_or_default()))
        })
        .collect()
}

#[must_use]
pub fn identified(html: &str, id: &str) -> Option<(String, String)> {
    let marker = format!("id=\"{id}\"");
    let start = html.find(&marker)?;
    let tag_start = html[..start].rfind('<')?;
    let tag = html[tag_start + 1..]
        .split(|character: char| character.is_whitespace() || character == '>')
        .next()
        .unwrap_or_default()
        .to_owned();
    let content = html[start..].split_once('>')?.1;
    let inner = content
        .split(&format!("</{tag}>"))
        .next()
        .unwrap_or_default();
    let first = inner
        .split('<')
        .next()
        .unwrap_or_default()
        .trim()
        .to_owned();
    Some((first, visible(inner)))
}
