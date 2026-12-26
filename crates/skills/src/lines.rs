//! The lines of a log.

use std::{
    fs,
    io::{self, BufRead, BufReader},
    path::Path,
};

/// Pasted images are in the logs as text.
const MAX_LINE: usize = 32 * 1024 * 1024;

/// Calls `each` for every line, without its line end. A line over the limit is skipped without being
/// held in memory, so one bad line cannot stop the server or hide the rest of the log.
pub fn each_line(file: &Path, each: impl FnMut(&[u8])) -> io::Result<()> {
    let reader = BufReader::with_capacity(64 * 1024, fs::File::open(file)?);
    read_lines(reader, MAX_LINE, each)
}

fn read_lines(
    mut reader: impl BufRead,
    limit: usize,
    mut each: impl FnMut(&[u8]),
) -> io::Result<()> {
    let mut line = Vec::new();
    let mut too_long = false;
    loop {
        let block = reader.fill_buf()?;
        if block.is_empty() {
            break;
        }
        let end = block.iter().position(|b| *b == b'\n');
        let part = &block[..end.unwrap_or(block.len())];
        too_long |= line.len() + part.len() > limit;
        if too_long {
            line = Vec::new();
        } else {
            line.extend_from_slice(part);
        }
        let used = part.len() + usize::from(end.is_some());
        reader.consume(used);
        if end.is_some() {
            if !too_long {
                each(&line);
            }
            line.clear();
            too_long = false;
        }
    }
    if !line.is_empty() {
        each(&line);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_a_line_that_is_too_long_and_reads_the_rest() {
        for block in [1, 3, 100] {
            let read = |text: &str| {
                let mut found = Vec::new();
                let reader = BufReader::with_capacity(block, text.as_bytes());
                read_lines(reader, 5, |line| {
                    found.push(String::from_utf8(line.into()).unwrap());
                })
                .unwrap();
                found
            };
            assert_eq!(
                read("a\n\nb漢\n12345\n123456\nend"),
                ["a", "", "b漢", "12345", "end"]
            );
            assert!(read("123456").is_empty() && read("").is_empty());
        }
    }
}
