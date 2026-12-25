use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};
use tempfile::TempDir;
use ureq::{Agent, config::RedirectAuthHeaders, http::Uri};

/// Where a catalog comes from, as written in `gpui-registry.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Location {
    /// `github:owner/repo`, a git URL or a folder relative to the project.
    /// The first two accept a trailing `#branch` or `#tag`.
    Address(String),
    Web(Web),
}

/// A website that serves the files of a catalog.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Web {
    url: String,
    /// The name of the environment variable that holds the token.
    #[serde(skip_serializing_if = "Option::is_none")]
    token: Option<String>,
}

/// A catalog open for reading.
pub enum Source {
    Folder {
        path: PathBuf,
        /// A folder cloned with git is deleted when done.
        _clone: Option<TempDir>,
    },
    Web {
        agent: Agent,
        url: String,
        /// The name of the variable and its value, if set.
        token: Option<(String, Option<String>)>,
    },
}

impl Source {
    pub fn open(location: &Location, base: &Path) -> Result<Self> {
        match location {
            Location::Address(address) => open_address(address, base),
            Location::Web(web) => open_web(web),
        }
    }

    pub fn read(&self, file: &str) -> Result<String> {
        let text = match self {
            Self::Folder { path, .. } => read_file(path, file)?,
            Self::Web { agent, url, token } => download(agent, url, token.as_ref(), file)?,
        };
        Ok(normalize(text))
    }
}

/// Git may write CRLF on Windows; it does not count as a difference.
pub fn normalize(text: String) -> String {
    text.replace("\r\n", "\n")
}

fn open_address(source: &str, base: &Path) -> Result<Source> {
    let (address, reference) = match source.split_once('#') {
        Some((address, reference)) => (address, Some(reference)),
        None => (source, None),
    };
    let url = if let Some(repository) = address.strip_prefix("github:") {
        Some(format!("https://github.com/{repository}.git"))
    } else if ["https://", "ssh://", "file://", "git@"]
        .iter()
        .any(|prefix| address.starts_with(prefix))
    {
        Some(address.to_owned())
    } else {
        None
    };
    match url {
        Some(url) => clone(&url, reference),
        None => {
            let path = base.join(source);
            if !path.is_dir() {
                bail!("no such folder: {}", path.display());
            }
            Ok(Source::Folder { path, _clone: None })
        }
    }
}

fn clone(url: &str, reference: Option<&str>) -> Result<Source> {
    let folder = tempfile::tempdir()?;
    let mut command = Command::new("git");
    command
        // Without access it fails instead of waiting for a password.
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["clone", "--quiet", "--depth", "1"]);
    if let Some(reference) = reference {
        command.arg(format!("--branch={reference}"));
    }
    let output = command
        .arg("--")
        .arg(url)
        .arg(folder.path())
        .stdin(Stdio::inherit())
        .output()
        .context("could not run git")?;
    if !output.status.success() {
        let errors = String::from_utf8_lossy(&output.stderr);
        bail!("could not clone {url}\n{}", errors.trim_end());
    }
    Ok(Source::Folder {
        path: folder.path().to_path_buf(),
        _clone: Some(folder),
    })
}

fn read_file(root: &Path, file: &str) -> Result<String> {
    let path = root.join(file);
    let error = || format!("could not read {}", path.display());
    // A symlink cannot bring in files from outside the catalog.
    let real = path.canonicalize().with_context(error)?;
    if !real.starts_with(root.canonicalize()?) {
        bail!("{file} points outside the catalog");
    }
    fs::read_to_string(real).with_context(error)
}

fn open_web(web: &Web) -> Result<Source> {
    let uri: Uri = web.url.parse().context("invalid `url`")?;
    // Without https, anyone on the network could read the token or change the code.
    let local = matches!(uri.host(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if uri.scheme_str() != Some("https") && !(local && uri.scheme_str() == Some("http")) {
        bail!("`url` is not https");
    }
    if web.url.contains(['?', '#', '@']) {
        bail!("`url` cannot have a user, a query or a `#`");
    }
    let token = web.token.as_ref().map(|name| {
        let valid = |c: char| c.is_ascii_alphanumeric() || c == '_';
        if name.is_empty()
            || name.starts_with(|c: char| c.is_ascii_digit())
            || !name.chars().all(valid)
        {
            // Not shown, because it may be the token itself, written by mistake.
            bail!("`token` is not a valid environment variable name");
        }
        let value = std::env::var(name).ok();
        let value = value.map(|value| value.trim().to_owned());
        Ok((name.clone(), value.filter(|value| !value.is_empty())))
    });
    let agent = Agent::config_builder()
        .https_only(!local)
        .http_status_as_error(false)
        // If the website redirects to another host, that host does not get the token.
        .redirect_auth_headers(RedirectAuthHeaders::SameHost)
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .into();
    Ok(Source::Web {
        agent,
        url: web.url.trim_end_matches('/').to_owned(),
        token: token.transpose()?,
    })
}

fn download(
    agent: &Agent,
    url: &str,
    token: Option<&(String, Option<String>)>,
    file: &str,
) -> Result<String> {
    if !file
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "-_./".contains(c))
    {
        bail!("file name not allowed: {file}");
    }
    let address = format!("{url}/{file}");
    let mut request = agent.get(&address);
    if let Some((_, Some(token))) = token {
        request = request.header("Authorization", format!("Bearer {token}"));
    }
    let error = || format!("could not download {address}");
    let mut response = request.call().with_context(error)?;
    match (response.status().as_u16(), token) {
        (200, _) => response.body_mut().read_to_string().with_context(error),
        (401 | 403, None) => {
            bail!("{address} requires a token, and the catalog has no `token`")
        }
        (401 | 403, Some((name, None))) => {
            bail!("{address} requires a token, and {name} is not set")
        }
        (401 | 403, Some((name, _))) => {
            bail!("the token in {name} has no access to {address}")
        }
        (status, _) => bail!("{address} responded {status}"),
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::{BufRead as _, BufReader, Write as _},
        net::TcpListener,
        sync::mpsc,
    };

    use super::*;

    fn git(folder: &Path, args: &[&str]) {
        let status = Command::new("git")
            .current_dir(folder)
            .args(["-c", "user.name=a", "-c", "user.email=a@example.com"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    fn clones_a_branch_or_tag() {
        let repository = tempfile::tempdir().unwrap();
        let file = repository.path().join("a");
        git(repository.path(), &["init", "--quiet"]);
        for version in ["1", "2"] {
            fs::write(&file, version).unwrap();
            git(repository.path(), &["add", "."]);
            git(repository.path(), &["commit", "--quiet", "-m", version]);
            git(repository.path(), &["tag", &format!("v{version}")]);
        }
        let path = repository.path().to_string_lossy().replace('\\', "/");
        let url = format!("file:///{}", path.trim_start_matches('/'));
        let read = |source: &str| {
            Source::open(&Location::Address(source.into()), Path::new("."))?.read("a")
        };
        assert_eq!(read(&url).unwrap(), "2");
        assert_eq!(read(&format!("{url}#v1")).unwrap(), "1");
        assert!(read(&format!("{url}#v3")).is_err());
    }

    /// A server that responds with `answer(path, authorization)` and reports each request.
    fn serve(
        answer: impl Fn(&str, &str) -> String + Send + 'static,
    ) -> (u16, mpsc::Receiver<(String, String)>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (sender, requests) = mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut lines = BufReader::new(&stream).lines().map(|line| line.unwrap());
                let first = lines.next().unwrap_or_default();
                let path = first.split(' ').nth(1).unwrap_or_default().to_owned();
                let mut authorization = String::new();
                for line in lines.take_while(|line| !line.is_empty()) {
                    if let Some((name, value)) = line.split_once(": ")
                        && name.eq_ignore_ascii_case("authorization")
                    {
                        authorization = value.to_owned();
                    }
                }
                let response = answer(&path, &authorization);
                let _ = sender.send((path, authorization));
                stream.write_all(response.as_bytes()).unwrap();
            }
        });
        (port, requests)
    }

    fn response(status: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    fn web(url: &str, value: Option<&str>) -> Source {
        let url = url.into();
        let mut source = open_web(&Web { url, token: None }).unwrap();
        if let Source::Web { token, .. } = &mut source {
            *token = value.map(|value| ("ACME_TOKEN".into(), Some(value.into())));
        }
        source
    }

    #[test]
    fn sends_the_token_and_explains_refusals() {
        let (port, _) = serve(|path, authorization| match (path, authorization) {
            ("/r/free.rs", _) => response("200 OK", "1\r\n2"),
            ("/r/paid.rs", "Bearer good") => response("200 OK", "paid"),
            ("/r/paid.rs", "") => response("401 Unauthorized", ""),
            ("/r/paid.rs", _) => response("403 Forbidden", ""),
            _ => response("404 Not Found", ""),
        });
        let url = format!("http://127.0.0.1:{port}/r/");
        assert_eq!(web(&url, None).read("free.rs").unwrap(), "1\n2");
        assert_eq!(web(&url, Some("good")).read("paid.rs").unwrap(), "paid");
        let error = |token, file: &str| web(&url, token).read(file).unwrap_err().to_string();
        assert!(error(None, "paid.rs").contains("has no `token`"));
        let refused = error(Some("secret"), "paid.rs");
        assert!(refused.contains("ACME_TOKEN") && !refused.contains("secret"));
        assert!(error(None, "missing.rs").contains("404"));
        assert!(error(None, "a?b.rs").contains("not allowed"));
    }

    #[test]
    fn does_not_send_the_token_to_another_host() {
        let (other, requests) = serve(|_, _| response("200 OK", "other"));
        let (port, _) = serve(move |_, _| {
            format!(
                "HTTP/1.1 302 Found\r\nLocation: http://localhost:{other}/a.rs\r\n\
                 Content-Length: 0\r\nConnection: close\r\n\r\n"
            )
        });
        let source = web(&format!("http://127.0.0.1:{port}"), Some("secret"));
        assert_eq!(source.read("a.rs").unwrap(), "other");
        assert_eq!(requests.recv().unwrap(), ("/a.rs".into(), String::new()));
    }

    #[test]
    fn rejects_unsafe_urls_and_tokens_in_the_file() {
        let open = |url: &str, token: Option<&str>| {
            open_web(&Web {
                url: url.into(),
                token: token.map(Into::into),
            })
        };
        assert!(open("https://a.com/r", Some("ACME_TOKEN")).is_ok());
        for url in [
            "http://a.com",
            "http://localhost@a.com",
            "https://u:p@a.com",
            "https://a.com?token=1",
            "a.com",
            "file:///a",
        ] {
            assert!(open(url, None).is_err(), "{url}");
        }
        let error = open("https://a.com", Some("sk-secret")).err().unwrap();
        assert!(!format!("{error:#}").contains("secret"));
    }
}
