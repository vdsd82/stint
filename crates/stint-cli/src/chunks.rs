//! Markdown in parts of a size that suits a language model, each with the
//! headings it stands under.
use serde_json::{Value, json};

/// About how many tokens a text is to a language model: four letters to
/// one, but for scripts whose letters are words or nearly so.
pub fn tokens(text: &str) -> usize {
    let (mut quarters, mut whole) = (0, 0);
    for c in text.chars() {
        match c as u32 {
            0..=0x2ff => quarters += 1,
            0x300..=0x2fff => quarters += 2,
            _ => whole += 1,
        }
    }
    whole + usize::div_ceil(quarters, 4)
}

/// The level of a heading, if the line is one.
fn heading(line: &str) -> Option<(usize, &str)> {
    let level = line.bytes().take_while(|c| *c == b'#').count();
    let text = line[level..].strip_prefix(' ')?.trim();
    ((1..=6).contains(&level) && !text.is_empty()).then_some((level, text))
}

/// Paragraphs, headings, lists, tables and code, each in one piece.
fn blocks(markdown: &str) -> Vec<String> {
    let (mut blocks, mut block, mut fenced) = (Vec::new(), String::new(), false);
    for line in markdown.lines() {
        let fence = line.trim_start().starts_with("```");
        let ends = !fenced && (line.trim().is_empty() || heading(line).is_some());
        if ends && !block.is_empty() {
            blocks.push(std::mem::take(&mut block));
        }
        fenced ^= fence;
        if line.trim().is_empty() && !fenced {
            continue;
        }
        if !block.is_empty() {
            block.push('\n');
        }
        block.push_str(line);
        if !fenced && heading(line).is_some() {
            blocks.push(std::mem::take(&mut block));
        }
    }
    blocks.extend((!block.is_empty()).then_some(block));
    blocks
}

/// Part what is too long by itself: at lines, then words, then anywhere.
fn cut(block: String, most: usize) -> Vec<String> {
    if tokens(&block) <= most {
        return vec![block];
    }
    let pieces: Vec<&str> = match ['\n', ' '].iter().find(|c| block.trim().contains(**c)) {
        Some(c) => block.split_inclusive(*c).collect(),
        None => {
            let ends = block.char_indices().map(|(at, _)| at).step_by(most.max(1));
            let mut ends: Vec<usize> = ends.collect();
            ends.push(block.len());
            ends.windows(2).map(|at| &block[at[0]..at[1]]).collect()
        }
    };
    // Parts of about one size, and not whole ones with a scrap at the end.
    let all = tokens(&block);
    let least = all.div_ceil(all.div_ceil(most));
    let (mut parts, mut part) = (Vec::new(), String::new());
    for piece in pieces {
        let so_far = tokens(&part);
        if !part.is_empty() && (so_far + tokens(piece) > most || so_far >= least) {
            parts.push(std::mem::take(&mut part));
        }
        if tokens(piece) > most {
            parts.extend(cut(piece.to_owned(), most));
        } else {
            part.push_str(piece);
        }
    }
    parts.push(part);
    let parts = parts.into_iter().map(|part| part.trim_end().to_owned());
    parts.filter(|part| !part.is_empty()).collect()
}

/// A part, and the headings over where it begins.
#[derive(Debug, PartialEq)]
pub struct Chunk {
    pub headings: Vec<String>,
    pub text: String,
}

/// Part Markdown into chunks of at most `most` tokens. A new one begins at
/// a heading, but for one right under that of a chunk that is still small.
pub fn split(markdown: &str, most: usize) -> Vec<Chunk> {
    let mut chunks: Vec<Chunk> = Vec::new();
    let mut path: Vec<(usize, String)> = Vec::new();
    // Whether the last chunk takes more, and the level of its last heading.
    let (mut open, mut under) = (false, 0);
    for block in blocks(markdown) {
        let titled = heading(&block).map(|(level, text)| (level, text.to_owned()));
        if let Some((level, text)) = &titled {
            path.retain(|(over, _)| over < level);
            path.push((*level, text.clone()));
            let small = chunks
                .last()
                .is_some_and(|chunk| tokens(&chunk.text) < most / 4);
            open &= small && *level > under;
            under = *level;
        }
        // The first piece goes with a small chunk, such as a heading alone.
        let begun = chunks.last().filter(|_| open);
        let begun = begun.map_or(0, |chunk| tokens(&chunk.text) + 1);
        let room = if begun < most / 4 { most - begun } else { most };
        for piece in cut(block, room) {
            if open
                && let Some(chunk) = chunks.last_mut()
                && tokens(&chunk.text) + tokens(&piece) < most
            {
                chunk.text.push_str("\n\n");
                chunk.text.push_str(&piece);
                continue;
            }
            // Its own first heading is in its text.
            let over = path.len() - usize::from(titled.is_some());
            chunks.push(Chunk {
                headings: path[..over].iter().map(|(_, text)| text.clone()).collect(),
                text: piece,
            });
            open = true;
        }
    }
    chunks
}

/// The chunks as clients get them.
pub fn told(markdown: &str, most: usize) -> Value {
    let chunks = split(markdown, most).into_iter();
    chunks
        .map(|chunk| {
            json!({"tokens":tokens(&chunk.text),"headings":chunk.headings,"text":chunk.text})
        })
        .collect()
}

/// One part of a text that is longer than its reader wants at once, and how
/// to read on.
pub fn part(text: &str, most: usize, part: usize) -> Result<String, String> {
    let chunks = split(text, most);
    let Some(chunk) = chunks.get(part.max(1) - 1) else {
        return Err(format!("There are {} parts", chunks.len()));
    };
    if chunks.len() == 1 {
        return Ok(chunk.text.clone());
    }
    let next = if part < chunks.len() {
        format!(" Read on with part {}.", part.max(1) + 1)
    } else {
        String::new()
    };
    let under = match chunk.headings.join(" > ") {
        path if path.is_empty() => String::new(),
        path => format!(" Under: {path}."),
    };
    let (part, all) = (part.max(1), chunks.len());
    Ok(format!(
        "[Part {part} of {all}.{under}{next}]\n\n{}",
        chunk.text
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_keep_to_their_size_and_say_where_they_stand() {
        let words = "word ".repeat(60);
        let page = format!(
            "# Guide\n\nHello.\n\n## Install\n\n{words}\n\n```sh\na\n\n# no heading\n```\n\n## Use\n\n{words}\n\n### Deep\n\n{words}{words}{words}"
        );
        let chunks = split(&page, 100);
        assert!(chunks.iter().all(|chunk| tokens(&chunk.text) <= 100));
        assert!(
            chunks[0]
                .text
                .starts_with("# Guide\n\nHello.\n\n## Install")
        );
        assert!(chunks[0].text.contains("a\n\n# no heading\n```"));
        let used = chunks.iter().find(|chunk| chunk.text.starts_with("## Use"));
        assert_eq!(used.unwrap().headings, ["Guide"]);
        let last = chunks.last().unwrap();
        assert_eq!(last.headings, ["Guide", "Use", "Deep"]);
        // Nothing is lost.
        let count = |text: &str| text.matches("word").count();
        let kept: usize = chunks.iter().map(|chunk| count(&chunk.text)).sum();
        assert_eq!(kept, count(&page));
    }

    #[test]
    fn one_long_word_is_cut_between_letters() {
        let chunks = split(&"é".repeat(1000), 50);
        assert!(chunks.len() >= 5);
        assert_eq!(
            chunks.iter().map(|c| c.text.chars().count()).sum::<usize>(),
            1000
        );
        assert!(split("", 50).is_empty());
        assert!(part("one", 50, 2).is_err());
        assert_eq!(part("one", 50, 1).unwrap(), "one");
    }
}
