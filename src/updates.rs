use crate::release_manifest::{
    INSTALLER_NAME, MANIFEST_NAME, MAX_MANIFEST_BYTES, ReleaseManifest, SIGNATURE_NAME,
    trusted_release_key,
};
use ed25519_dalek::VerifyingKey;
use semver::Version;
use serde::Deserialize;
use std::error::Error;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{self, Command};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tempfile::{Builder, NamedTempFile, TempPath};
use ureq::http::Uri;
use ureq::tls::{TlsConfig, TlsProvider};
use windows::Win32::Storage::FileSystem::FILE_SHARE_READ;
use winreg::RegKey;
use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WOW64_64KEY};

const LATEST: &str = "https://api.github.com/repos/kadragon/korus-handy-hotkeys/releases/latest";
const ASSETS: &str = "https://github.com/kadragon/korus-handy-hotkeys/releases/download";
const MAX_RELEASE_JSON: usize = 256 * 1024;
const PACKAGE_PREFIX: &str = "handy-update-";
const UNINSTALL_KEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Uninstall\KorusHandyHotkeys";
const APP_EXE: &str = "korus-handy-hotkeys.exe";

type CheckResult<T> = Result<T, Box<dyn Error>>;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum ExitReason {
    #[default]
    Other,
    TrayExit,
}

#[derive(Clone)]
struct Config {
    key: VerifyingKey,
    directory: PathBuf,
    installation: PathBuf,
    current: Version,
}

pub(crate) struct Updates {
    config: Option<Config>,
    state: Arc<Mutex<UpdateState>>,
}

struct UpdateState {
    checking: bool,
    text: &'static str,
    ready: Option<StagedUpdate>,
}

impl UpdateState {
    fn status(&self) -> String {
        self.ready.as_ref().map_or_else(
            || self.text.to_owned(),
            |ready| {
                format!(
                    "Version {} is ready. Use tray Exit to install it.",
                    ready.version
                )
            },
        )
    }

    fn begin(&mut self) {
        self.checking = true;
        self.text = "Checking for updates…";
    }

    fn finish(&mut self, result: CheckResult<Option<StagedUpdate>>) {
        self.checking = false;
        match result {
            Ok(Some(update)) => self.ready = Some(update),
            Ok(None) => self.text = "No newer stable version is available.",
            Err(_) => self.text = "The update check or verification could not complete.",
        }
    }

    fn take_on_exit(&mut self, reason: ExitReason) -> Option<StagedUpdate> {
        if reason == ExitReason::TrayExit {
            self.ready.take()
        } else {
            None
        }
    }
}

impl Updates {
    pub(crate) fn new(root: &Path) -> Self {
        let (config, text) = match trusted_release_key() {
            Ok(Some(key)) if cfg!(target_arch = "x86_64") => match registered_installation() {
                Some(installation) => {
                    let directory = root.join("updates");
                    discard_staged_files(&directory);
                    let current =
                        Version::parse(env!("CARGO_PKG_VERSION")).expect("valid Cargo version");
                    (
                        Some(Config {
                            key,
                            directory,
                            installation,
                            current,
                        }),
                        "Waiting to check for updates.",
                    )
                }
                None => (None, "Automatic updates require the per-user installation."),
            },
            Ok(None) => (None, "Local build. Automatic updates are disabled."),
            _ => (None, "Automatic updates are disabled for this build."),
        };
        Self {
            config,
            state: Arc::new(Mutex::new(UpdateState {
                checking: false,
                text,
                ready: None,
            })),
        }
    }

    pub(crate) fn status(&self) -> String {
        self.state.lock().map_or_else(
            |_| "Update status is unavailable.".into(),
            |state| state.status(),
        )
    }

    pub(crate) fn check(&self) {
        let Some(config) = self.config.clone() else {
            return;
        };
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if state.checking {
            return;
        }
        let newest = state
            .ready
            .as_ref()
            .map_or_else(|| config.current.clone(), |ready| ready.version.clone());
        state.begin();
        drop(state);
        let worker_state = Arc::clone(&self.state);
        if std::thread::Builder::new()
            .name("handy-update".into())
            .spawn(move || {
                let result = request_update(&config, &newest);
                if let Ok(mut state) = worker_state.lock() {
                    state.finish(result);
                }
            })
            .is_err()
            && let Ok(mut state) = self.state.lock()
        {
            state.finish(Err(
                io::Error::other("Could not start the update worker").into()
            ));
        }
    }

    pub(crate) fn on_exit(&self, reason: ExitReason) -> CheckResult<()> {
        let Some(config) = &self.config else {
            return Ok(());
        };
        let update = self
            .state
            .lock()
            .ok()
            .and_then(|mut state| state.take_on_exit(reason));
        if let Some(update) = update
            && registered_installation().as_ref() == Some(&config.installation)
        {
            let mut destination = OsString::from("/D=");
            destination.push(&config.installation);
            launch_staged(update, &config.current, &config.key, |path| {
                Command::new(path)
                    .arg("/S")
                    .arg(format!("/WAITPID={}", process::id()))
                    .raw_arg(&destination)
                    .spawn()?;
                Ok(())
            })?;
        }
        Ok(())
    }
}

fn registered_installation() -> Option<PathBuf> {
    let hive = RegKey::predef(HKEY_CURRENT_USER);
    let key = hive
        .open_subkey_with_flags(UNINSTALL_KEY, KEY_READ | KEY_WOW64_64KEY)
        .ok()?;
    let path = PathBuf::from(key.get_value::<String, _>("InstallLocation").ok()?);
    let executable = std::env::current_exe().ok()?;
    if !path.is_absolute()
        || fs::canonicalize(path.join(APP_EXE)).ok()? != fs::canonicalize(executable).ok()?
    {
        return None;
    }
    Some(path)
}

fn discard_staged_files(directory: &Path) {
    if let Ok(entries) = fs::read_dir(directory) {
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|kind| kind.is_file())
                && entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.starts_with(PACKAGE_PREFIX) && name.ends_with(".exe"))
            {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

struct StagedUpdate {
    version: Version,
    manifest: Vec<u8>,
    signature: Vec<u8>,
    installer: NamedTempFile,
}

#[derive(Deserialize)]
struct LatestRelease {
    tag_name: String,
    draft: bool,
    prerelease: bool,
}

fn request_update(config: &Config, newest: &Version) -> CheckResult<Option<StagedUpdate>> {
    let tls = TlsConfig::builder()
        .provider(TlsProvider::NativeTls)
        .build();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .https_only(true)
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(25)))
        .user_agent("KorusHandyHotkeys")
        .build()
        .into();
    let response = agent
        .get(LATEST)
        .header("Accept", "application/vnd.github+json")
        .call()?;
    if response.status().as_u16() == 404 {
        return Ok(None);
    }
    if !response.status().is_success() {
        return Err("Release check did not succeed".into());
    }
    let latest = serde_json::from_slice(&read_limited(
        response.into_body().into_reader(),
        MAX_RELEASE_JSON,
    )?)?;
    stage_release(config, newest, latest, |tag, asset| {
        download_asset(&agent, format!("{ASSETS}/{tag}/{asset}"))
    })
}

fn download_asset(agent: &ureq::Agent, mut url: String) -> CheckResult<Box<dyn Read>> {
    for _ in 0..4 {
        let response = agent.get(&url).call()?;
        if response.status().is_success() {
            return Ok(Box::new(response.into_body().into_reader()));
        }
        if !response.status().is_redirection() {
            break;
        }
        let location = response
            .headers()
            .get("Location")
            .ok_or("Release redirect has no location")?
            .to_str()?;
        let uri: Uri = location.parse()?;
        if !is_release_download(&uri) {
            return Err("Unexpected release download host".into());
        }
        url = location.to_owned();
    }
    Err("Release download did not succeed".into())
}

fn is_release_download(uri: &Uri) -> bool {
    uri.scheme_str() == Some("https")
        && uri.port_u16().is_none_or(|port| port == 443)
        && uri
            .authority()
            .is_some_and(|authority| !authority.as_str().contains('@'))
        && matches!(
            uri.host(),
            Some(
                "github.com"
                    | "release-assets.githubusercontent.com"
                    | "objects.githubusercontent.com"
            )
        )
}

fn stage_release(
    config: &Config,
    newest: &Version,
    latest: LatestRelease,
    fetch: impl Fn(&str, &str) -> CheckResult<Box<dyn Read>>,
) -> CheckResult<Option<StagedUpdate>> {
    if latest.draft || latest.prerelease {
        return Ok(None);
    }
    let version = Version::parse(
        latest
            .tag_name
            .strip_prefix('v')
            .ok_or("Invalid release tag")?,
    )?;
    if &version <= newest || !version.pre.is_empty() || !version.build.is_empty() {
        return Ok(None);
    }
    let tag = format!("v{version}");
    if tag != latest.tag_name {
        return Err("Release tag is not canonical".into());
    }
    let manifest = read_limited(fetch(&tag, MANIFEST_NAME)?, MAX_MANIFEST_BYTES)?;
    let signature = read_limited(fetch(&tag, SIGNATURE_NAME)?, 64)?;
    let verified = ReleaseManifest::verify(&manifest, &signature, &config.key)?;
    if verified.version() != &version {
        return Err("Signed version does not match the release tag".into());
    }
    fs::create_dir_all(&config.directory)?;
    let mut installer = Builder::new()
        .prefix(PACKAGE_PREFIX)
        .suffix(".exe")
        .tempfile_in(&config.directory)?;
    let mut source = fetch(&tag, INSTALLER_NAME)?.take(verified.installer_bytes() + 1);
    let written = io::copy(&mut source, installer.as_file_mut())?;
    if written != verified.installer_bytes() {
        return Err("Installer download length differs from the signed manifest".into());
    }
    installer.as_file_mut().seek(SeekFrom::Start(0))?;
    verified.verify_installer(installer.as_file_mut())?;
    Ok(Some(StagedUpdate {
        version,
        manifest,
        signature,
        installer,
    }))
}

fn read_limited(reader: impl Read, limit: usize) -> CheckResult<Vec<u8>> {
    let mut bytes = Vec::new();
    reader.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err("Release response exceeds its size limit".into());
    }
    Ok(bytes)
}

fn launch_staged(
    stage: StagedUpdate,
    current: &Version,
    key: &VerifyingKey,
    launch: impl FnOnce(&Path) -> io::Result<()>,
) -> CheckResult<()> {
    let verified = ReleaseManifest::verify(&stage.manifest, &stage.signature, key)?;
    if verified.version() <= current || verified.version() != &stage.version {
        return Err("Staged version is not a newer verified release".into());
    }
    let path = stage.installer.into_temp_path();
    let input = locked_installer(&path)?;
    verified.verify_installer(&input)?;
    launch(&path)?;
    drop(input);
    path.keep()?;
    Ok(())
}

fn locked_installer(path: &TempPath) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .open(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    use std::io::{Cursor, Write};
    use std::process::Stdio;

    struct Fixture {
        config: Config,
        signing: SigningKey,
        _temporary: tempfile::TempDir,
    }

    impl Fixture {
        fn new() -> Self {
            let temporary = tempfile::tempdir().unwrap();
            let signing = SigningKey::from_bytes(&[42; 32]);
            Self {
                config: Config {
                    key: signing.verifying_key(),
                    directory: temporary.path().join("updates"),
                    installation: temporary.path().to_owned(),
                    current: Version::new(1, 0, 0),
                },
                signing,
                _temporary: temporary,
            }
        }

        fn stage(
            &self,
            tag: &str,
            signed_version: Version,
            payload: &[u8],
            download: &[u8],
        ) -> CheckResult<Option<StagedUpdate>> {
            let manifest = ReleaseManifest::for_installer(signed_version, payload).unwrap();
            let manifest = serde_json::to_vec(&manifest).unwrap();
            let signature = self.signing.sign(&manifest).to_bytes();
            stage_release(
                &self.config,
                &self.config.current,
                release(tag),
                |tag_received, asset| {
                    assert_eq!(tag_received, tag);
                    let bytes = match asset {
                        MANIFEST_NAME => &manifest,
                        SIGNATURE_NAME => &signature[..],
                        INSTALLER_NAME => download,
                        _ => panic!("unexpected asset"),
                    };
                    Ok(Box::new(Cursor::new(bytes.to_vec())))
                },
            )
        }
    }

    fn release(tag: &str) -> LatestRelease {
        LatestRelease {
            tag_name: tag.into(),
            draft: false,
            prerelease: false,
        }
    }

    #[test]
    fn rejects_mismatched_versions_and_changed_or_oversized_downloads() {
        let fixture = Fixture::new();
        let payload = b"synthetic package";
        let version = Version::new(1, 1, 0);
        assert!(
            fixture
                .stage("v1.2.0", version.clone(), payload, payload)
                .is_err()
        );
        assert!(
            fixture
                .stage("v1.1.0", version.clone(), payload, b"synthetic packagE")
                .is_err()
        );
        assert!(
            fixture
                .stage("v1.1.0", version, payload, b"synthetic package!")
                .is_err()
        );
        assert!(
            fs::read_dir(fixture.config.directory)
                .unwrap()
                .next()
                .is_none()
        );
    }

    #[test]
    fn older_prerelease_and_offline_checks_leave_existing_state_usable() {
        let fixture = Fixture::new();
        for latest in [release("v0.9.0"), release("v1.0.0"), release("v2.0.0-rc.1")] {
            let result = stage_release(&fixture.config, &fixture.config.current, latest, |_, _| {
                panic!("non-upgrade must not request assets")
            });
            assert!(result.unwrap().is_none());
        }
        let result = stage_release(
            &fixture.config,
            &fixture.config.current,
            release("v1.1.0"),
            |_, _| Err(io::Error::other("synthetic offline").into()),
        );
        assert!(!fixture.config.directory.exists());
        let mut state = UpdateState {
            checking: false,
            text: "Waiting",
            ready: None,
        };
        state.begin();
        assert!(state.status().starts_with("Checking"));
        state.finish(result);
        assert!(!state.checking);
        assert!(state.status().contains("could not complete"));
        assert!(state.take_on_exit(ExitReason::TrayExit).is_none());
    }

    #[test]
    fn only_tray_exit_takes_a_staged_installer_and_a_changed_file_never_launches() {
        let fixture = Fixture::new();
        let bytes = b"synthetic package";
        let ready = fixture
            .stage("v1.1.0", Version::new(1, 1, 0), bytes, bytes)
            .unwrap();
        let mut state = UpdateState {
            checking: false,
            text: "Waiting",
            ready,
        };
        assert!(state.status().contains("Version 1.1.0 is ready"));
        assert!(state.take_on_exit(ExitReason::Other).is_none());
        let mut ready = state.take_on_exit(ExitReason::TrayExit).unwrap();
        ready
            .installer
            .as_file_mut()
            .seek(SeekFrom::Start(0))
            .unwrap();
        ready.installer.as_file_mut().write_all(b"X").unwrap();
        let result = launch_staged(ready, &fixture.config.current, &fixture.config.key, |_| {
            panic!("a changed staged installer must never launch")
        });
        assert!(result.is_err());
        assert!(state.take_on_exit(ExitReason::TrayExit).is_none());
    }

    #[test]
    fn verifies_and_spawns_a_locked_synthetic_windows_executable() {
        let fixture = Fixture::new();
        let payload = fs::read(std::env::current_exe().unwrap()).unwrap();
        let ready = fixture
            .stage("v1.1.0", Version::new(1, 1, 0), &payload, &payload)
            .unwrap()
            .unwrap();
        launch_staged(
            ready,
            &fixture.config.current,
            &fixture.config.key,
            |path| {
                let status = Command::new(path)
                    .arg("--list")
                    .stdout(Stdio::null())
                    .status()?;
                assert!(status.success());
                Ok(())
            },
        )
        .unwrap();
    }

    #[test]
    fn limits_redirects_to_https_git_hub_download_hosts() {
        for url in [
            "https://github.com/releases",
            "https://release-assets.githubusercontent.com/path",
        ] {
            assert!(is_release_download(&url.parse().unwrap()));
        }
        for url in [
            "http://github.com/releases",
            "https://github.com:8080/releases",
            "https://github.com.example/releases",
            "https://user@github.com/releases",
        ] {
            assert!(!is_release_download(&url.parse().unwrap()));
        }
    }
}
