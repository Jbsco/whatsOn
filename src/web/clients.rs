/*******************************************************************************
 *  Client downloads - serve native desktop client artifacts
 *
 *  The server distributes the native client the way it distributes the web
 *  client: artifacts staged under a `clients/` directory (a sibling of the
 *  web root in a deployed release; WHATSON_CLIENTS_DIR overrides) are listed
 *  at /api/clients and served at /clients/{filename}. Re-downloading after a
 *  server upgrade is the update pathway — the server advertises the client
 *  build that matches itself.
 *
 *  Artifact naming: whatson-desktop-<version>-<os>-<arch>.<ext>
 *  e.g. whatson-desktop-c8380b69-linux-x86_64.tar.gz
 *       whatson-desktop-c8380b69-windows-x86_64.zip
 ******************************************************************************/

use axum::{
    body::Body,
    extract::Path,
    http::{header, StatusCode},
    response::Response,
    Json,
};
use serde::Serialize;
use std::path::PathBuf;

/// One downloadable client artifact.
#[derive(Serialize)]
pub struct ClientArtifact {
    pub filename: String,
    pub os: String,
    pub arch: String,
    pub version: String,
    pub size_bytes: u64,
}

/// Where client artifacts live: WHATSON_CLIENTS_DIR, else `clients/` next to
/// the web root (the deployed-release layout), else `./clients`.
fn clients_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("WHATSON_CLIENTS_DIR") {
        return PathBuf::from(dir);
    }
    if let Some(root) = std::env::var_os("WHATSON_WEB_ROOT") {
        if let Some(parent) = PathBuf::from(root).parent() {
            return parent.join("clients");
        }
    }
    PathBuf::from("clients")
}

/// Parse `whatson-desktop-<version>-<os>-<arch>.<ext>`; version may itself
/// contain dashes (git describe), so os/arch anchor from the right.
fn parse_artifact(name: &str) -> Option<(String, String, String)> {
    let stem = name
        .strip_suffix(".tar.gz")
        .or_else(|| name.strip_suffix(".zip"))?;
    let rest = stem.strip_prefix("whatson-desktop-")?;
    let mut parts: Vec<&str> = rest.rsplitn(3, '-').collect();
    if parts.len() != 3 {
        return None;
    }
    parts.reverse(); // [version, os, arch]
    Some((
        parts[0].to_string(),
        parts[1].to_string(),
        parts[2].to_string(),
    ))
}

/// GET /api/clients — list the available native-client artifacts.
pub async fn list_clients() -> Json<Vec<ClientArtifact>> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(clients_dir()) {
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if let Some((version, os, arch)) = parse_artifact(&name) {
                if let Ok(meta) = entry.metadata() {
                    out.push(ClientArtifact {
                        filename: name,
                        os,
                        arch,
                        version,
                        size_bytes: meta.len(),
                    });
                }
            }
        }
    }
    out.sort_by(|a, b| a.filename.cmp(&b.filename));
    Json(out)
}

/// GET /clients/{filename} — download an artifact. Only names that parse as
/// artifacts are served (no traversal; the name is a plain component).
pub async fn download_client(Path(filename): Path<String>) -> Result<Response, StatusCode> {
    if filename.contains('/') || filename.contains("..") || parse_artifact(&filename).is_none() {
        return Err(StatusCode::NOT_FOUND);
    }
    let path = clients_dir().join(&filename);
    let data = tokio::fs::read(&path)
        .await
        .map_err(|_| StatusCode::NOT_FOUND)?;
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{}\"", filename),
        )
        .header(header::CONTENT_LENGTH, data.len())
        .body(Body::from(data))
        .unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_artifact_names() {
        assert_eq!(
            parse_artifact("whatson-desktop-c8380b69-linux-x86_64.tar.gz"),
            Some(("c8380b69".into(), "linux".into(), "x86_64".into()))
        );
        // git-describe versions contain dashes; os/arch anchor from the right
        assert_eq!(
            parse_artifact("whatson-desktop-v2.0-31-gc8380b69-windows-x86_64.zip"),
            Some((
                "v2.0-31-gc8380b69".into(),
                "windows".into(),
                "x86_64".into()
            ))
        );
        assert_eq!(parse_artifact("whatson-desktop.tar.gz"), None);
        assert_eq!(parse_artifact("evil.txt"), None);
    }
}
