//! Paired desktops can fetch a signed index and two fixed archives. There
//! is no upload route, file name parameter or command to install anything.
use super::{Peer, Shared};
use anyhow::{Result, bail, ensure};
use axum::{
    body::Body,
    extract::State,
    http::{StatusCode, header},
    response::Response,
};
use sha2::{Digest, Sha256};
use std::{io, path::Path, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub(crate) const INDEX: &str = "/v2/sync/builds";
pub(crate) const MAC: &str = "/v2/sync/builds/macos-aarch64";
pub(crate) const LINUX: &str = "/v2/sync/builds/linux-x86_64";
const LIMIT: u64 = 536_870_912;
const MAX_INDEX: usize = 16384;

pub(super) async fn serve(
    State(s): State<Shared>,
    uri: axum::http::Uri,
) -> Result<Response, StatusCode> {
    let (file, limit) = match uri.path() {
        INDEX => ("index.json", MAX_INDEX as u64),
        MAC => ("macos-aarch64.tar.gz", LIMIT),
        LINUX => ("linux-x86_64.tar.gz", LIMIT),
        _ => return Err(StatusCode::NOT_FOUND),
    };
    let dir = s.store.directory().join("desktop-builds");
    let path = dir.join(file);
    for item in [&dir, &path] {
        let meta = tokio::fs::symlink_metadata(item)
            .await
            .map_err(|_| StatusCode::NOT_FOUND)?;
        if meta.is_symlink() || (item == &path && !meta.is_file()) {
            return Err(StatusCode::NOT_FOUND);
        }
    }
    let file = tokio::fs::File::open(path)
        .await
        .map_err(|_| StatusCode::NOT_FOUND)?;
    let size = file
        .metadata()
        .await
        .map_err(|_| StatusCode::NOT_FOUND)?
        .len();
    if !(1..=limit).contains(&size) {
        return Err(StatusCode::NOT_FOUND);
    }
    let stream = futures_util::stream::try_unfold(file.take(size), |mut reader| async move {
        let mut buf = vec![0; 65536];
        let bytes = reader.read(&mut buf).await?;
        buf.truncate(bytes);
        Ok::<_, io::Error>((bytes != 0).then_some((buf, reader)))
    });
    Response::builder()
        .header(header::CONTENT_LENGTH, size)
        .body(Body::from_stream(stream))
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

impl Peer {
    pub(crate) async fn build_index(&self) -> Result<Option<Vec<u8>>> {
        let (status, raw) = self.answer(INDEX, None, MAX_INDEX).await?;
        if status == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        ensure!(status == StatusCode::OK, "Build check failed ({status})");
        Ok(Some(raw))
    }

    pub(crate) async fn download_build(
        &self,
        dest: &Path,
        size: u64,
        digest: &str,
        progress: impl Fn(u64) -> bool,
    ) -> Result<()> {
        let path = match (std::env::consts::OS, std::env::consts::ARCH) {
            ("macos", "aarch64") => MAC,
            ("linux", "x86_64") => LINUX,
            _ => bail!("Unsupported desktop"),
        };
        ensure!((1..=LIMIT).contains(&size), "Invalid build size");
        let mut response = self
            .open(path, None)?
            .timeout(Duration::from_secs(600))
            .send()
            .await?;
        ensure!(
            response.status() == StatusCode::OK && response.content_length() == Some(size),
            "Build changed. Check for updates again."
        );
        let mut file = tokio::fs::File::create_new(dest).await?;
        let mut hash = Sha256::new();
        let mut total = 0u64;
        for _ in 0..=size {
            let Some(chunk) = response.chunk().await? else {
                ensure!(
                    total == size && format!("{:x}", hash.finalize()) == digest,
                    "The download did not match the signed build."
                );
                file.flush().await?;
                return Ok(());
            };
            total = total.saturating_add(u64::try_from(chunk.len())?);
            ensure!(total <= size && progress(total), "Download stopped");
            hash.update(&chunk);
            file.write_all(&chunk).await?;
        }
        bail!("Invalid build stream")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, routing::get};

    #[tokio::test]
    async fn native_package_checks_length_digest_cancellation_and_destination() -> Result<()> {
        let api = Router::new()
            .route(INDEX, get(|| async { "index" }))
            .route(MAC, get(|| async { "package" }))
            .route(LINUX, get(|| async { "package" }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let peer = Peer::new(&format!("http://{}", listener.local_addr()?), "Bearer test")?;
        let server = tokio::spawn(async move { axum::serve(listener, api).await });
        let dir = tempfile::tempdir()?;
        let file = |name| dir.path().join(name);
        let hash = format!("{:x}", Sha256::digest(b"package"));
        assert_eq!(peer.build_index().await?, Some(b"index".to_vec()));
        peer.download_build(&file("ok"), 7, &hash, |n| n <= 7)
            .await?;
        assert_eq!(std::fs::read(file("ok"))?, b"package");
        for (name, size, digest, allow) in [
            ("wrong", 7, "bad", true),
            ("short", 6, &hash, true),
            ("cancel", 7, &hash, false),
            ("ok", 7, &hash, true),
        ] {
            assert!(
                peer.download_build(&file(name), size, digest, |_| allow)
                    .await
                    .is_err()
            );
        }
        server.abort();
        let _ = server.await;
        Ok(())
    }
}
