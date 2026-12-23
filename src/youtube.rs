//! Downloads the audio of a YouTube video with yt-dlp.
//!
//! Uses the yt-dlp already on the computer if there is one. Otherwise, or if that copy fails (YouTube
//! changes often and old versions stop working), it downloads the official release into the app's own
//! data folder, checked against the published SHA-256. From then on it uses its own copy, and
//! refreshes that the same way when it fails.

use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, anyhow, bail};
use sha2::{Digest, Sha256};
use tempfile::TempDir;

use crate::progress::Progress;

const RELEASE: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download";
/// Longer videos are refused rather than downloaded.
const MAX_HOURS: u32 = 3;
/// The app's own yt-dlp isn't downloaded again if it's newer than this.
const FRESH: Duration = Duration::from_secs(24 * 60 * 60);

/// A downloaded song. The file is deleted when this is dropped.
pub struct Download {
    pub title: String,
    pub path: PathBuf,
    pub(crate) _dir: TempDir,
}

impl Download {
    /// The title made safe to use as a file name, with the right ending.
    pub fn file_name(&self) -> String {
        /// Most disks allow 255 bytes.
        const LONGEST: usize = 200;
        let mut name: String = self
            .title
            .chars()
            .map(|c| match c {
                '/' | '\\' | ':' | '|' => '-',
                '*' | '?' | '"' | '<' | '>' => ' ',
                c if c.is_control() => ' ',
                c => c,
            })
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        name.truncate(name.floor_char_boundary(LONGEST));
        // A leading dot would hide the file.
        let name = match name.trim_matches(['.', ' ']) {
            "" => "YouTube audio",
            name => name,
        };
        match self.path.extension() {
            Some(ending) => format!("{name}.{}", ending.to_string_lossy()),
            None => name.to_owned(),
        }
    }

    /// Copies the audio to `to`, exactly as YouTube sent it.
    pub fn save(&self, to: &Path) -> Result<()> {
        fs::copy(&self.path, to)
            .map(drop)
            .with_context(|| format!("Couldn't save to {}", to.display()))
    }
}

/// The link as a full URL, if it points at a single YouTube video.
pub fn parse_url(text: &str) -> Option<String> {
    let text = text.trim();
    let rest = text
        .strip_prefix("https://")
        .or_else(|| text.strip_prefix("http://"))
        .unwrap_or(text);
    if rest.contains(char::is_whitespace) {
        return None;
    }
    let (host, path) = rest.split_once('/')?;
    let host = host.to_ascii_lowercase();
    let is_video = match host.as_str() {
        "youtu.be" => !path.is_empty(),
        "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com" => {
            (path.starts_with("watch?") && path.contains("v="))
                || ["shorts/", "live/", "embed/"]
                    .iter()
                    .any(|p| path.starts_with(p))
        }
        _ => false,
    };
    is_video.then(|| format!("https://{host}/{path}"))
}

pub fn download(url: &str, progress: &Progress) -> Result<Download> {
    let own = own_copy()?;
    let fresh = age(&own).is_some_and(|age| age < FRESH);
    let Some(tool) = Some(own)
        .filter(|p| p.is_file())
        .or_else(|| find_tool("yt-dlp"))
    else {
        return run(&install(progress)?, url, progress);
    };
    match run(&tool, url, progress) {
        Err(e) if !fresh && progress.check().is_ok() && !is_final(&e.to_string()) => {
            // Most likely out of date. If a new copy can't be had, the first error is the useful one.
            match install(progress) {
                Ok(tool) => run(&tool, url, progress),
                Err(_) => Err(e),
            }
        }
        result => result,
    }
}

fn age(path: &Path) -> Option<Duration> {
    SystemTime::now()
        .duration_since(fs::metadata(path).ok()?.modified().ok()?)
        .ok()
}

/// Shown when YouTube blocks the connection for making many requests.
const BLOCKED: &str = "YouTube is limiting downloads from your connection right now. Wait a while \
                       and try again, or choose a file instead.";

/// True for errors a newer yt-dlp wouldn't fix: about the video itself, or a blocked connection.
fn is_final(error: &str) -> bool {
    let video = [
        "unavailable",
        "Private video",
        "removed",
        "members-only",
        "live stream",
        "hours",
        "not exist",
    ];
    std::iter::once(BLOCKED)
        .chain(video)
        .any(|s| error.contains(s))
}

fn run(tool: &Path, url: &str, progress: &Progress) -> Result<Download> {
    progress.stage("Contacting YouTube");
    let dir = tempfile::Builder::new().prefix("downbeat-").tempdir()?;
    let mut command = Command::new(tool);
    command
        .args([
            "--ignore-config",
            "--no-playlist",
            "--no-simulate",
            "--newline",
            "--progress",
        ])
        .args([
            "--format",
            "bestaudio[ext=m4a]/bestaudio[ext=webm]/bestaudio/best",
        ])
        .args([
            "--match-filters",
            &format!("!is_live & duration<?{}", MAX_HOURS * 3600),
        ])
        .args([
            "--progress-template",
            "download:PROGRESS %(progress.downloaded_bytes)s \
             %(progress.total_bytes,progress.total_bytes_estimate)s",
        ])
        .args([
            "--print",
            "before_dl:TITLE %(title)s",
            "--print",
            "after_move:FILE %(filepath)s",
        ])
        .arg("--output")
        .arg(dir.path().join("audio.%(ext)s"));
    // yt-dlp solves YouTube's JavaScript challenges with Deno unless told of another runtime.
    if find_tool("deno").is_none()
        && let Some(node) = find_tool("node")
    {
        command
            .arg("--js-runtimes")
            .arg(format!("node:{}", node.display()));
    }
    command
        .args(["--", url])
        .env("PATH", search_path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hide_console(&mut command);
    let mut child = command
        .spawn()
        .context("Couldn't start the YouTube downloader.")?;

    let (sender, lines) = mpsc::channel();
    forward_lines(child.stdout.take().expect("piped"), sender.clone());
    forward_lines(child.stderr.take().expect("piped"), sender);

    let (mut title, mut file, mut error) = (None, None, None);
    loop {
        if let Err(cancelled) = progress.check() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(cancelled);
        }
        let line = match lines.recv_timeout(Duration::from_millis(100)) {
            Ok(line) => line,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        if let Some(rest) = line.strip_prefix("TITLE ") {
            title = Some(rest.to_owned());
        } else if let Some(rest) = line.strip_prefix("FILE ") {
            file = Some(PathBuf::from(rest));
        } else if let Some(rest) = line.strip_prefix("PROGRESS ") {
            progress.set("Downloading the audio", fraction(rest));
        } else if let Some(rest) = line.strip_prefix("ERROR: ") {
            error = Some(readable(rest));
        }
    }
    let status = child.wait()?;
    match (file, error) {
        (Some(path), _) if status.success() => Ok(Download {
            title: title.unwrap_or_else(|| "YouTube video".into()),
            path,
            _dir: dir,
        }),
        (_, Some(error)) => Err(anyhow!(error)),
        // A video refused by --match-filters is skipped without an error.
        (None, None) if status.success() => {
            bail!("That's a live stream or longer than {MAX_HOURS} hours, so it can't be analysed.")
        }
        _ => bail!("The YouTube download failed. Check your connection and try again."),
    }
}

/// "1024 4096" as 0.25. yt-dlp writes NA for a size it doesn't know.
fn fraction(progress: &str) -> Option<f32> {
    let (done, total) = progress.split_once(' ')?;
    let (done, total): (f32, f32) = (done.parse().ok()?, total.trim().parse().ok()?);
    (total > 0.0).then(|| (done / total).min(1.0))
}

/// "[youtube] dQw4w9WgXcQ: Video unavailable. Long advice" as "YouTube said: Video unavailable."
fn readable(error: &str) -> String {
    if error.contains("not a bot") || error.contains("HTTP Error 429") {
        return BLOCKED.to_owned();
    }
    let message = error
        .strip_prefix('[')
        .and_then(|e| e.split_once(": "))
        .map_or(error, |(_, message)| message);
    let first = message.split_once(". ").map_or(message, |(first, _)| first);
    format!("YouTube said: {}.", first.trim_end_matches('.'))
}

fn forward_lines(pipe: impl Read + Send + 'static, sender: mpsc::Sender<String>) {
    thread::spawn(move || {
        for line in BufReader::new(pipe).split(b'\n').map_while(Result::ok) {
            if sender
                .send(String::from_utf8_lossy(&line).trim_end().to_owned())
                .is_err()
            {
                break;
            }
        }
    });
}

/// `PATH` plus the usual install folders, which apps opened from the Finder don't get.
fn search_path() -> std::ffi::OsString {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    dirs.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    if let Some(home) = dirs::home_dir() {
        dirs.extend([".local/bin", ".deno/bin"].map(|d| home.join(d)));
    }
    std::env::join_paths(dirs).unwrap_or_default()
}

fn find_tool(name: &str) -> Option<PathBuf> {
    let name = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    std::env::split_paths(&search_path())
        .map(|dir| dir.join(&name))
        .find(|p| p.is_file())
}

/// The official build for this computer, and the program's name inside it.
fn release_asset() -> Option<(&'static str, &'static str)> {
    Some(match (std::env::consts::OS, std::env::consts::ARCH) {
        // The single-file macOS build unpacks itself on every launch, which takes over 10 seconds.
        ("macos", _) => ("yt-dlp_macos.zip", "yt-dlp_macos"),
        ("windows", "aarch64") => ("yt-dlp_arm64.exe", "yt-dlp_arm64.exe"),
        ("windows", _) => ("yt-dlp.exe", "yt-dlp.exe"),
        ("linux", "aarch64") => ("yt-dlp_linux_aarch64", "yt-dlp_linux_aarch64"),
        ("linux", "x86_64") => ("yt-dlp_linux", "yt-dlp_linux"),
        _ => return None,
    })
}

/// Where this app keeps its own yt-dlp, whether or not it's there yet.
fn own_copy() -> Result<PathBuf> {
    let data = dirs::data_local_dir().context("Couldn't find a folder for app data.")?;
    let program = release_asset().map_or("yt-dlp", |(_, program)| program);
    Ok(data.join("Downbeat").join("yt-dlp").join(program))
}

fn install(progress: &Progress) -> Result<PathBuf> {
    const STAGE: &str = "Getting the latest YouTube downloader";
    progress.stage(STAGE);
    let (asset, program) =
        release_asset().context("Install yt-dlp to use YouTube links on this computer.")?;
    let sums = String::from_utf8(fetch("SHA2-256SUMS", |_| progress.check())?)?;
    let archive = fetch(asset, |fraction| {
        progress.set(STAGE, fraction);
        progress.check()
    })?;
    let actual: String = Sha256::digest(&archive)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if checksum_for(&sums, asset) != Some(actual.as_str()) {
        bail!("The YouTube downloader didn't match its published checksum, so it wasn't used.");
    }

    // Prepared beside the final folder then renamed, so a crash can't leave a half-written copy.
    let path = own_copy()?;
    let folder = path.parent().context("no app folder")?;
    let parent = folder.parent().context("no app folder")?;
    fs::create_dir_all(parent)?;
    let staging = tempfile::Builder::new()
        .prefix("yt-dlp-")
        .tempdir_in(parent)?;
    let staged = staging.path().join(program);
    if asset.ends_with(".zip") {
        let zip = tempfile::NamedTempFile::new_in(parent)?;
        fs::write(zip.path(), &archive)?;
        let unpacked = Command::new("/usr/bin/ditto")
            .args(["-x", "-k"])
            .args([zip.path(), staging.path()])
            .status()?;
        if !unpacked.success() || !staged.is_file() {
            bail!("The YouTube downloader couldn't be unpacked.");
        }
    } else {
        fs::write(&staged, &archive)?;
    }
    #[cfg(unix)]
    fs::set_permissions(&staged, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    // The archive keeps its build date; `download` needs to know when it was installed.
    fs::File::options()
        .append(true)
        .open(&staged)?
        .set_modified(SystemTime::now())?;
    if folder.exists() {
        fs::remove_dir_all(folder)?;
    }
    fs::rename(staging.path(), folder)?;
    Ok(path)
}

/// Downloads a file from the yt-dlp release. `report` hears the fraction done and can stop it.
fn fetch(name: &str, report: impl Fn(Option<f32>) -> Result<()>) -> Result<Vec<u8>> {
    let response = ureq::get(format!("{RELEASE}/{name}"))
        .call()
        .context("Couldn't download the YouTube downloader. Check your connection.")?;
    let body = response.into_body();
    let total = body.content_length();
    let mut reader = body.into_with_config().limit(200 << 20).reader();
    let mut bytes = Vec::new();
    let mut chunk = vec![0; 64 << 10];
    loop {
        report(total.map(|t| bytes.len() as f32 / t.max(1) as f32))?;
        match reader.read(&mut chunk)? {
            0 => return Ok(bytes),
            n => bytes.extend_from_slice(&chunk[..n]),
        }
    }
}

fn checksum_for<'a>(sums: &'a str, asset: &str) -> Option<&'a str> {
    sums.lines()
        .filter_map(|l| l.split_once("  "))
        .find(|(_, name)| *name == asset)
        .map(|(sum, _)| sum)
}

#[cfg(windows)]
fn hide_console(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn hide_console(_: &mut Command) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_make_safe_file_names() {
        let name = |title: &str| {
            let dir = tempfile::tempdir().unwrap();
            let download = Download {
                title: title.into(),
                path: dir.path().join("audio.m4a"),
                _dir: dir,
            };
            download.file_name()
        };
        assert_eq!(name("Take Five"), "Take Five.m4a");
        assert_eq!(name("AC/DC: \"T.N.T.\"?"), "AC-DC- T.N.T.m4a");
        assert_eq!(name("../../etc/passwd"), "-..-etc-passwd.m4a");
        assert_eq!(name(" ... "), "YouTube audio.m4a");
        assert_eq!(name("Für Elise 🎹"), "Für Elise 🎹.m4a");
        assert!(name(&"é".repeat(300)).len() <= 204);
    }

    #[test]
    fn accepts_video_links() {
        for link in [
            "https://www.youtube.com/watch?v=vmDDOFXSgAs",
            "youtube.com/watch?v=vmDDOFXSgAs&list=PL123",
            "  https://youtu.be/vmDDOFXSgAs?t=10 ",
            "https://music.youtube.com/watch?v=vmDDOFXSgAs",
            "https://www.youtube.com/shorts/vmDDOFXSgAs",
        ] {
            assert!(parse_url(link).is_some(), "{link}");
        }
        assert_eq!(parse_url("youtu.be/abc").unwrap(), "https://youtu.be/abc");
    }

    #[test]
    fn rejects_everything_else() {
        for text in [
            "",
            "take five",
            "https://example.com/watch?v=vmDDOFXSgAs",
            "https://youtube.com.evil.test/watch?v=x",
            "https://www.youtube.com/@somechannel",
            "https://youtu.be/",
            "--exec=rm",
        ] {
            assert_eq!(parse_url(text), None, "{text}");
        }
    }

    #[test]
    fn reads_yt_dlp_output() {
        assert_eq!(fraction("1024 4096"), Some(0.25));
        assert_eq!(fraction("1024 NA"), None);
        assert_eq!(
            readable("[youtube] dQw4w9WgXcQ: Video unavailable. This video is private"),
            "YouTube said: Video unavailable."
        );
        assert_eq!(readable("Something else"), "YouTube said: Something else.");
        let blocked = readable("[youtube] QDYfEBY9NM4: Sign in to confirm you’re not a bot. Use");
        assert!(blocked.starts_with("YouTube is limiting") && is_final(&blocked));
    }

    #[test]
    fn finds_the_exact_checksum() {
        let sums = "aaa  yt-dlp\nbbb  yt-dlp_macos\nccc  yt-dlp_macos.zip\n";
        assert_eq!(checksum_for(sums, "yt-dlp_macos"), Some("bbb"));
        assert_eq!(checksum_for(sums, "yt-dlp_mac"), None);
    }
}
