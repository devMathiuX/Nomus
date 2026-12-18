//! Updates from GitHub releases: find the latest release, download the package for this
//! install, check its SHA-256 against the release's checksum list and put it in place.
//!
//! What gets replaced depends on how Nomus was installed:
//!
//! * Windows (zip): `nomus.exe`, swapped in place while it runs.
//! * Linux `AppImage`: the `.AppImage` file itself (the `APPIMAGE` variable names it).
//! * Linux tar.gz: the `nomus` binary, swapped in place while it runs.
//! * Linux .deb (installed under `/usr`): the package, installed with `pkexec dpkg -i`
//!   (the system asks for the password).
//! * Flatpak: not handled here; Flatpak updates it.
//! * macOS (dmg): the whole `Nomus.app` bundle, copied from the mounted disk image.
//!
//! The running copy keeps working until the user restarts.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};

/// The GitHub repository releases come from.
pub const REPO: &str = "devMathiuX/Nomus";

/// The download page (GitHub Pages).
pub const DOWNLOAD_PAGE: &str = "https://devmathiux.github.io/Nomus/";

/// The version of this build.
pub fn current_version() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("the crate version is valid semver")
}

/// A downloadable file attached to a release.
#[derive(Debug, Clone, Deserialize)]
pub struct Asset {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: u64,
}

/// A published release.
#[derive(Debug, Clone)]
pub struct Release {
    pub version: Version,
    /// Release notes (Markdown, from the changelog).
    pub notes: String,
    pub assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct ApiRelease {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<Asset>,
}

/// Parses the GitHub API's JSON for one release.
pub fn parse_release(json: &str) -> Result<Release> {
    let api: ApiRelease = serde_json::from_str(json).context("unexpected reply from GitHub")?;
    if api.draft || api.prerelease {
        bail!("{} is not a final release", api.tag_name);
    }
    let version = Version::parse(api.tag_name.trim_start_matches('v'))
        .with_context(|| format!("release tag {} is not a version", api.tag_name))?;
    Ok(Release {
        version,
        notes: api.body.unwrap_or_default(),
        assets: api.assets,
    })
}

impl Release {
    /// Whether this release is newer than `current`.
    pub fn is_newer_than(&self, current: &Version) -> bool {
        self.version > *current
    }

    fn asset(&self, pred: impl Fn(&str) -> bool) -> Option<&Asset> {
        self.assets.iter().find(|a| pred(&a.name))
    }

    /// The package that updates this install, if the release has one.
    pub fn package_asset(&self, kind: &Package) -> Option<&Asset> {
        let suffix = kind.asset_suffix();
        self.asset(|n| n.starts_with("nomus-") && n.ends_with(suffix))
    }
}

/// How this copy of Nomus was installed, which decides the package to download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Package {
    /// Windows zip with `nomus.exe`.
    WindowsZip,
    /// Linux `AppImage` at this path.
    AppImage(PathBuf),
    /// Linux tar.gz with the `nomus` binary.
    LinuxTarGz,
    /// Linux .deb, installed system-wide.
    Deb,
    /// macOS disk image with `Nomus.app`.
    MacDmg,
}

impl Package {
    /// The package kind for the running install, or `None` on platforms without
    /// published builds.
    pub fn detect() -> Option<Self> {
        if cfg!(windows) {
            Some(Self::WindowsZip)
        } else if cfg!(target_os = "macos") {
            Some(Self::MacDmg)
        } else if cfg!(target_os = "linux") && cfg!(target_arch = "x86_64") {
            if std::env::var_os("FLATPAK_ID").is_some() {
                return None; // Flatpak updates the app itself.
            }
            let system = std::env::current_exe().is_ok_and(|e| e.starts_with("/usr"));
            Some(match std::env::var_os("APPIMAGE") {
                Some(p) if !p.is_empty() => Self::AppImage(PathBuf::from(p)),
                _ if system => Self::Deb,
                _ => Self::LinuxTarGz,
            })
        } else {
            None
        }
    }

    /// End of the release file name for this package (see `release.yml`).
    pub fn asset_suffix(&self) -> &'static str {
        match self {
            Self::WindowsZip => "-windows-x86_64.zip",
            Self::AppImage(_) => "-x86_64.AppImage",
            Self::LinuxTarGz => "-linux-x86_64.tar.gz",
            Self::Deb => "-linux-amd64.deb",
            Self::MacDmg => "-macos-universal.dmg",
        }
    }

    /// The checksum list the release job writes for this package's OS.
    pub fn checksums_name(&self) -> &'static str {
        match self {
            Self::WindowsZip => "SHA256SUMS-Windows.txt",
            Self::AppImage(_) | Self::LinuxTarGz | Self::Deb => "SHA256SUMS-Linux.txt",
            Self::MacDmg => "SHA256SUMS-macOS.txt",
        }
    }
}

/// Finds the hash for `file` in a `sha256sum`-style list.
pub fn expected_sha256(sums: &str, file: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        (name == file && hash.len() == 64).then(|| hash.to_ascii_lowercase())
    })
}

fn agent() -> ureq::Agent {
    // `ring` keeps the build free of C/CMake toolchains beyond a C compiler; the download
    // is also verified against the release checksums, so classic key exchange is enough.
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .unversioned_rustls_crypto_provider(Arc::new(provider))
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .user_agent(concat!("Nomus/", env!("CARGO_PKG_VERSION")))
        .timeout_connect(Some(Duration::from_secs(15)))
        .build()
        .into()
}

/// Asks GitHub for the latest final release.
pub fn fetch_latest() -> Result<Release> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let json = agent()
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .call()
        .context("could not reach GitHub")?
        .body_mut()
        .read_to_string()?;
    parse_release(&json)
}

/// Downloads `asset` to `dest`, reporting progress in `0.0..=1.0`. Returns its SHA-256.
fn download(asset: &Asset, dest: &Path, progress: &dyn Fn(f32)) -> Result<String> {
    use std::fmt::Write as _;

    let mut resp = agent()
        .get(&asset.browser_download_url)
        .call()
        .with_context(|| format!("could not download {}", asset.name))?;
    let total = resp.body().content_length().unwrap_or(asset.size).max(1);
    let mut reader = resp.body_mut().with_config().limit(u64::MAX).reader();
    let mut file = fs::File::create(dest)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut done = 0u64;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n])?;
        done += n as u64;
        progress((done as f64 / total as f64).min(1.0) as f32);
    }
    file.sync_all()?;
    let mut hex = String::with_capacity(64);
    for b in hasher.finalize() {
        let _ = write!(hex, "{b:02x}");
    }
    Ok(hex)
}

/// A scratch folder that is removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<Self> {
        let dir = std::env::temp_dir().join(format!("nomus-update-{}", std::process::id()));
        if dir.exists() {
            fs::remove_dir_all(&dir)?;
        }
        fs::create_dir_all(&dir)?;
        Ok(Self(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Downloads, verifies and installs `release` over this install. `exe` is the path the
/// running program was started from (read at startup, before anything was replaced).
pub fn install(
    release: &Release,
    package: &Package,
    exe: &Path,
    progress: &dyn Fn(f32),
) -> Result<()> {
    let asset = release
        .package_asset(package)
        .ok_or_else(|| anyhow!("this release has no package for this system"))?;
    let sums_asset = release
        .asset(|n| n == package.checksums_name())
        .ok_or_else(|| anyhow!("this release has no checksums to verify the download"))?;

    let scratch = Scratch::new()?;
    let sums_path = scratch.0.join(&sums_asset.name);
    download(sums_asset, &sums_path, &|_| {})?;
    let sums = fs::read_to_string(&sums_path)?;
    let expected = expected_sha256(&sums, &asset.name)
        .ok_or_else(|| anyhow!("{} is missing from the checksums", asset.name))?;

    let pkg_path = scratch.0.join(&asset.name);
    let actual = download(asset, &pkg_path, progress)?;
    if actual != expected {
        bail!("the download is damaged (checksum mismatch); nothing was changed");
    }
    apply(package, &pkg_path, &scratch.0, exe)
}

/// Whether a zip entry is the Windows executable (any folder, any letter case).
#[cfg(any(windows, test))]
fn is_executable_name(name: &str) -> bool {
    Path::new(name)
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("nomus.exe"))
}

#[cfg(windows)]
fn apply(_package: &Package, pkg: &Path, scratch: &Path, _exe: &Path) -> Result<()> {
    let mut archive = zip::ZipArchive::new(fs::File::open(pkg)?)?;
    let new_exe = scratch.join("nomus.exe");
    let mut found = false;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let name = entry.name()?;
        let is_exe = is_executable_name(name.as_ref());
        if is_exe {
            std::io::copy(&mut entry, &mut fs::File::create(&new_exe)?)?;
            found = true;
            break;
        }
    }
    if !found {
        bail!("nomus.exe is missing from the package");
    }
    self_replace::self_replace(&new_exe).context("could not replace nomus.exe")
}

#[cfg(target_os = "linux")]
fn apply(package: &Package, pkg: &Path, scratch: &Path, _exe: &Path) -> Result<()> {
    match package {
        Package::AppImage(target) => replace_appimage(pkg, target),
        Package::Deb => install_deb(pkg),
        _ => replace_from_tarball(pkg, scratch),
    }
}

/// Installs a downloaded .deb system-wide through polkit. If that is not possible the
/// package is saved to the Downloads folder for the user to open.
#[cfg(target_os = "linux")]
fn install_deb(pkg: &Path) -> Result<()> {
    let status = std::process::Command::new("pkexec")
        .arg("dpkg")
        .arg("-i")
        .arg(pkg)
        .status();
    if status.is_ok_and(|s| s.success()) {
        return Ok(());
    }
    let downloads = directories::UserDirs::new()
        .and_then(|d| d.download_dir().map(Path::to_path_buf))
        .unwrap_or_else(std::env::temp_dir);
    let name = pkg.file_name().unwrap_or_default();
    let saved = downloads.join(name);
    fs::copy(pkg, &saved).context("could not save the package")?;
    bail!(
        "could not install automatically; open {} to install it",
        saved.display()
    )
}

#[cfg(target_os = "linux")]
fn replace_appimage(pkg: &Path, target: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let mut staged = target.as_os_str().to_owned();
    staged.push(".new");
    let staged = PathBuf::from(staged);
    fs::copy(pkg, &staged).with_context(|| {
        format!(
            "could not write next to {} (permissions?)",
            target.display()
        )
    })?;
    fs::set_permissions(&staged, fs::Permissions::from_mode(0o755))?;
    fs::rename(&staged, target).with_context(|| format!("could not replace {}", target.display()))
}

#[cfg(target_os = "linux")]
fn replace_from_tarball(pkg: &Path, scratch: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let gz = flate2::read::GzDecoder::new(fs::File::open(pkg)?);
    let mut archive = tar::Archive::new(gz);
    let new_exe = scratch.join("nomus");
    let mut found = false;
    for entry in archive.entries()? {
        let mut entry = entry?;
        let is_bin = entry.header().entry_type().is_file()
            && entry.path()?.file_name().is_some_and(|n| n == "nomus");
        if is_bin {
            std::io::copy(&mut entry, &mut fs::File::create(&new_exe)?)?;
            found = true;
            break;
        }
    }
    if !found {
        bail!("the nomus binary is missing from the package");
    }
    fs::set_permissions(&new_exe, fs::Permissions::from_mode(0o755))?;
    self_replace::self_replace(&new_exe).context("could not replace the nomus binary")
}

/// The `Nomus.app` bundle that contains `exe`, if any.
pub fn mac_bundle(exe: &Path) -> Option<PathBuf> {
    exe.ancestors()
        .find(|p| p.extension().is_some_and(|e| e == "app"))
        .map(Path::to_path_buf)
}

#[cfg(target_os = "macos")]
fn apply(_package: &Package, pkg: &Path, scratch: &Path, exe: &Path) -> Result<()> {
    use std::process::Command;

    let bundle = mac_bundle(exe)
        .ok_or_else(|| anyhow!("Nomus is not running from an app bundle; update it by hand"))?;
    let parent = bundle
        .parent()
        .ok_or_else(|| anyhow!("unexpected app location"))?;
    let mount = scratch.join("mnt");
    fs::create_dir_all(&mount)?;
    let status = Command::new("hdiutil")
        .args([
            "attach",
            "-nobrowse",
            "-readonly",
            "-noautoopen",
            "-quiet",
            "-mountpoint",
        ])
        .arg(&mount)
        .arg(pkg)
        .status()?;
    if !status.success() {
        bail!("could not open the disk image");
    }
    let staged = parent.join(".Nomus.app.new");
    let _ = fs::remove_dir_all(&staged);
    let copied = Command::new("ditto")
        .arg(mount.join("Nomus.app"))
        .arg(&staged)
        .status();
    let _ = Command::new("hdiutil")
        .args(["detach", "-quiet", "-force"])
        .arg(&mount)
        .status();
    if !copied?.success() {
        let _ = fs::remove_dir_all(&staged);
        bail!(
            "could not copy Nomus.app next to {} (permissions?)",
            bundle.display()
        );
    }
    let old = parent.join(".Nomus.app.old");
    let _ = fs::remove_dir_all(&old);
    fs::rename(&bundle, &old).context("could not move the old app aside")?;
    if let Err(e) = fs::rename(&staged, &bundle) {
        let _ = fs::rename(&old, &bundle);
        return Err(e).context("could not put the new app in place");
    }
    let _ = fs::remove_dir_all(&old);
    Ok(())
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn apply(_package: &Package, _pkg: &Path, _scratch: &Path, _exe: &Path) -> Result<()> {
    bail!("updates are not supported on this system")
}

/// Starts the freshly installed copy. Call it as the app exits.
pub fn relaunch(package: &Package, exe: &Path) -> Result<()> {
    use std::process::Command;

    match package {
        Package::AppImage(path) => Command::new(path).spawn()?,
        Package::MacDmg => match mac_bundle(exe) {
            Some(bundle) => Command::new("open").arg("-n").arg(bundle).spawn()?,
            None => Command::new(exe).spawn()?,
        },
        Package::WindowsZip | Package::LinuxTarGz | Package::Deb => Command::new(exe).spawn()?,
    };
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r####"{
        "tag_name": "v0.2.0",
        "html_url": "https://github.com/devMathiuX/Nomus/releases/tag/v0.2.0",
        "draft": false,
        "prerelease": false,
        "body": "### Added\n- CLAP plugins",
        "assets": [
            {"name": "nomus-0.2.0-windows-x86_64.zip", "browser_download_url": "https://x/w.zip", "size": 10},
            {"name": "nomus-0.2.0-macos-universal.dmg", "browser_download_url": "https://x/m.dmg", "size": 20},
            {"name": "nomus-0.2.0-x86_64.AppImage", "browser_download_url": "https://x/a", "size": 30},
            {"name": "nomus-0.2.0-linux-x86_64.tar.gz", "browser_download_url": "https://x/l.tgz", "size": 40},
            {"name": "nomus-0.2.0-linux-amd64.deb", "browser_download_url": "https://x/d.deb", "size": 45},
            {"name": "nomus-0.2.0-windows-x86_64-setup.exe", "browser_download_url": "https://x/s.exe", "size": 50},
            {"name": "SHA256SUMS-Linux.txt", "browser_download_url": "https://x/s", "size": 1}
        ]
    }"####;

    #[test]
    fn parses_release_and_compares_versions() {
        let r = parse_release(SAMPLE).unwrap();
        assert_eq!(r.version, Version::new(0, 2, 0));
        assert!(r.is_newer_than(&Version::new(0, 1, 0)));
        assert!(!r.is_newer_than(&Version::new(0, 2, 0)));
        assert!(!r.is_newer_than(&Version::new(1, 0, 0)));
        assert!(r.notes.contains("CLAP"));
    }

    #[test]
    fn picks_the_package_for_each_install() {
        let r = parse_release(SAMPLE).unwrap();
        let name = |p: Package| r.package_asset(&p).map(|a| a.name.clone());
        assert_eq!(
            name(Package::WindowsZip).as_deref(),
            Some("nomus-0.2.0-windows-x86_64.zip")
        );
        assert_eq!(
            name(Package::MacDmg).as_deref(),
            Some("nomus-0.2.0-macos-universal.dmg")
        );
        assert_eq!(
            name(Package::AppImage("/x".into())).as_deref(),
            Some("nomus-0.2.0-x86_64.AppImage")
        );
        assert_eq!(
            name(Package::LinuxTarGz).as_deref(),
            Some("nomus-0.2.0-linux-x86_64.tar.gz")
        );
        assert_eq!(
            name(Package::Deb).as_deref(),
            Some("nomus-0.2.0-linux-amd64.deb")
        );
    }

    #[test]
    fn rejects_prereleases_and_bad_tags() {
        let pre = SAMPLE.replace("\"prerelease\": false", "\"prerelease\": true");
        assert!(parse_release(&pre).is_err());
        let bad = SAMPLE.replace(r#""tag_name": "v0.2.0""#, r#""tag_name": "nightly""#);
        assert!(parse_release(&bad).is_err());
    }

    #[test]
    fn reads_checksum_lists() {
        let h = "a".repeat(64);
        let sums = format!(
            "{h}  nomus-0.2.0-x86_64.AppImage\n{}  *other.zip\n",
            "b".repeat(64)
        );
        assert_eq!(
            expected_sha256(&sums, "nomus-0.2.0-x86_64.AppImage"),
            Some(h)
        );
        assert_eq!(expected_sha256(&sums, "other.zip"), Some("b".repeat(64)));
        assert_eq!(expected_sha256(&sums, "missing"), None);
    }

    #[test]
    fn identifies_the_windows_executable_by_name() {
        assert!(is_executable_name("nomus.exe"));
        assert!(is_executable_name("Nomus.EXE"));
        assert!(is_executable_name("package/bin/nomus.exe"));
        assert!(!is_executable_name("nomus.dll"));
    }

    #[test]
    fn finds_the_mac_bundle() {
        assert_eq!(
            mac_bundle(Path::new("/Applications/Nomus.app/Contents/MacOS/nomus")),
            Some(PathBuf::from("/Applications/Nomus.app"))
        );
        assert_eq!(mac_bundle(Path::new("/usr/local/bin/nomus")), None);
    }
}
