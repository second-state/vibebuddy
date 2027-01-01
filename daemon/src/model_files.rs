//! Files of the models that run on this computer: downloaded when they are first needed, checked, and kept in the
//! state directory under `models/`.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};

const TIMEOUT: Duration = Duration::from_secs(900);

/// A file as it is served, before any unpacking.
pub struct Download<'a> {
    pub url: &'a str,
    /// In bytes; a server that sends more is cut off.
    pub size: u64,
    /// Lowercase hex.
    pub sha256: &'a str,
}

/// `models/<name>` in the state directory. The name carries the version, so another version never meets old files.
pub fn dir(name: &str) -> Option<PathBuf> {
    Some(crate::config::state_dir()?.join("models").join(name))
}

/// Downloads to `target`, which appears only complete and checked; anything else is removed. `progress` gets the bytes
/// so far. Blocking. The partial file is named after the process, so two processes don't write into one file.
pub fn download(file: &Download, target: &Path, progress: &mut dyn FnMut(u64)) -> Result<(), String> {
    let partial = partial(target);
    let done = fetch(file, &partial, progress)
        .and_then(|()| std::fs::rename(&partial, target).map_err(|error| format!("{}: {error}", target.display())));
    if done.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    done
}

/// Where to write `target` until it is complete, beside it so that a rename moves it into place.
pub fn partial(target: &Path) -> PathBuf {
    let name = target.file_name().unwrap_or_default().to_string_lossy();
    target.with_file_name(format!(".{name}.{}.partial", std::process::id()))
}

fn fetch(file: &Download, partial: &Path, progress: &mut dyn FnMut(u64)) -> Result<(), String> {
    let url = file.url;
    let mut response = crate::speech::agent(TIMEOUT).get(url).call().map_err(|error| format!("downloading {url}: {error}"))?;
    if !response.status().is_success() {
        return Err(format!("downloading {url}: {}", response.status()));
    }
    let on_disk = |error: std::io::Error| format!("{}: {error}", partial.display());
    if let Some(parent) = partial.parent() {
        std::fs::create_dir_all(parent).map_err(on_disk)?;
    }
    let mut out = std::fs::File::create(partial).map_err(on_disk)?;
    let mut body = response.body_mut().with_config().limit(file.size + 1).reader();
    let (mut hash, mut so_far, mut buffer) = (Sha256::new(), 0, vec![0; 64 * 1024]);
    loop {
        let read = body.read(&mut buffer).map_err(|error| format!("downloading {url}: {error}"))?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
        out.write_all(&buffer[..read]).map_err(on_disk)?;
        so_far += read as u64;
        progress(so_far);
    }
    let digest: String = hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
    if so_far != file.size || digest != file.sha256 {
        return Err(format!("{url} is {so_far} bytes with sha256 {digest}, not {} bytes with {}", file.size, file.sha256));
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Serves `body` to every request, on a local port.
    pub(crate) fn serve(body: &'static [u8]) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let _ = stream.read(&mut [0; 2048]);
                let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = stream.write_all(body);
            }
        });
        base
    }

    #[test]
    fn a_download_appears_only_when_its_size_and_sha256_are_right() {
        let url = serve(b"a model");
        let dir = crate::voice_keys::tests::scratch("model-files");
        let target = dir.join("model.bin");
        let sha256: String = Sha256::digest(b"a model").iter().map(|byte| format!("{byte:02x}")).collect();
        for (size, sha256) in [(7, "00"), (6, sha256.as_str()), (8, sha256.as_str())] {
            assert!(download(&Download { url: &url, size, sha256 }, &target, &mut |_| {}).is_err());
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "nothing is left behind");
        }
        let mut last = 0;
        download(&Download { url: &url, size: 7, sha256: &sha256 }, &target, &mut |so_far| last = so_far).unwrap();
        assert_eq!((std::fs::read(&target).unwrap().as_slice(), last), (&b"a model"[..], 7));
        let _ = std::fs::remove_dir_all(dir);
    }
}
