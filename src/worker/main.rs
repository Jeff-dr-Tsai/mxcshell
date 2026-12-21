use std::{
    fs::{self, File},
    io::{self, BufRead, Read, Seek, SeekFrom, Write},
    net::TcpStream,
    path::Path,
    process::ExitCode,
    time::{Duration, Instant},
};

use mxc_artifact_workspace::{Operation, Outcome, REQUEST_LIMIT, Reply, TEXT_LIMIT};

fn main() -> ExitCode {
    match process_request() {
        Ok(code) => code,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn process_request() -> Result<ExitCode, Box<dyn std::error::Error>> {
    let mut message = Vec::new();
    io::stdin()
        .lock()
        .take(REQUEST_LIMIT + 1)
        .read_until(b'\n', &mut message)?;
    if message.len() as u64 > REQUEST_LIMIT || message.last() != Some(&b'\n') {
        return Err("Expected one bounded, newline-delimited JSON request.".into());
    }
    let operation: Operation = serde_json::from_slice(&message)?;
    if matches!(operation, Operation::Exit) {
        return Ok(ExitCode::from(42));
    }
    let timer = Instant::now();
    let result = match operation {
        Operation::Health { challenge } => Ok(Outcome::Healthy { challenge }),
        Operation::List { directory } => list(&directory),
        Operation::Read { path, offset } => read(&path, offset),
        Operation::Write { path, text } => write(&path, &text),
        Operation::Connect { address } => {
            TcpStream::connect_timeout(&address, Duration::from_secs(2)).map(|_| Outcome::Connected)
        }
        Operation::Exit => unreachable!(),
    }
    .unwrap_or_else(Outcome::from_io);
    let reply = Reply {
        result,
        operation_ms: timer.elapsed().as_secs_f64() * 1_000.0,
    };
    let mut stdout = io::stdout().lock();
    serde_json::to_writer(&mut stdout, &reply)?;
    stdout.write_all(b"\n")?;
    Ok(ExitCode::SUCCESS)
}

fn list(path: &Path) -> io::Result<Outcome> {
    let mut names = Vec::new();
    for entry in fs::read_dir(path)?.take(257) {
        names.push(entry?.file_name().to_string_lossy().into_owned());
    }
    if names.len() > 256 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Directory listing exceeds 256 entries.",
        ));
    }
    names.sort();
    Ok(Outcome::Listed(names))
}

fn read(path: &Path, offset: u64) -> io::Result<Outcome> {
    let mut file = File::open(path)?;
    if offset > file.metadata()?.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Read offset exceeds the file length.",
        ));
    }
    file.seek(SeekFrom::Start(offset))?;
    let mut bytes = Vec::with_capacity(TEXT_LIMIT + 1);
    file.take((TEXT_LIMIT + 1) as u64).read_to_end(&mut bytes)?;
    let more = bytes.len() > TEXT_LIMIT;
    let page = &bytes[..bytes.len().min(TEXT_LIMIT)];
    let text = match std::str::from_utf8(page) {
        Ok(text) => text,
        Err(error) if more && error.error_len().is_none() => {
            // The next page starts at the beginning of the split character.
            std::str::from_utf8(&page[..error.valid_up_to()]).map_err(io::Error::other)?
        }
        Err(error) => return Err(io::Error::new(io::ErrorKind::InvalidData, error)),
    };
    if offset == 0 && !more {
        return Ok(Outcome::Read(text.into()));
    }
    Ok(Outcome::ReadPage {
        text: text.into(),
        offset,
        next_offset: more.then(|| offset + text.len() as u64),
    })
}

fn write(path: &Path, text: &str) -> io::Result<Outcome> {
    if text.len() > TEXT_LIMIT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Text size exceeds 24,000 bytes.",
        ));
    }
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Expected a file path."))?;
    let mut temp = tempfile::Builder::new()
        .prefix(".mxc-")
        .tempfile_in(parent)?;
    temp.write_all(text.as_bytes())?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(path)
        .map_err(|failure| failure.error)?;
    Ok(Outcome::Created)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paged_read_preserves_a_character_that_crosses_the_page_boundary() {
        let temp = tempfile::NamedTempFile::new().unwrap();
        let first = "a".repeat(TEXT_LIMIT - 1);
        let rest = "臺灣🦀\n";
        fs::write(temp.path(), format!("{first}{rest}")).unwrap();
        let boundary = first.len() as u64;
        assert_eq!(
            read(temp.path(), 0).unwrap(),
            Outcome::ReadPage {
                text: first,
                offset: 0,
                next_offset: Some(boundary),
            }
        );
        assert_eq!(
            read(temp.path(), boundary).unwrap(),
            Outcome::ReadPage {
                text: rest.into(),
                offset: boundary,
                next_offset: None,
            }
        );
        assert_eq!(
            read(temp.path(), boundary + 1).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(
            read(temp.path(), boundary + rest.len() as u64 + 1)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn complete_first_page_retains_the_single_string_response() {
        let temp = tempfile::NamedTempFile::new().unwrap();
        let text = "a".repeat(TEXT_LIMIT);
        fs::write(temp.path(), &text).unwrap();
        assert_eq!(read(temp.path(), 0).unwrap(), Outcome::Read(text));
    }
}
