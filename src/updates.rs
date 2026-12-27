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
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tempfile::{Builder, NamedTempFile, TempPath};
use ureq::http::Uri;
use ureq::tls::{TlsConfig, TlsProvider};
use windows::Win32::Foundation::{DUPLICATE_HANDLE_OPTIONS, DuplicateHandle, HANDLE};
use windows::Win32::Storage::FileSystem::FILE_SHARE_READ;
use windows::Win32::System::Threading::{
    GetCurrentProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
};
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

enum ReleaseCheck {
    Current,
    Unchanged,
    Staged(StagedUpdate),
}

impl UpdateState {
    fn status(&self) -> String {
        if self.checking {
            return self.text.to_owned();
        }
        self.ready.as_ref().map_or_else(
            || self.text.to_owned(),
            |ready| {
                format!(
                    "버전 {} 업데이트가 준비되었습니다. 트레이 메뉴에서 [종료]를 누르면 설치합니다.",
                    ready.version
                )
            },
        )
    }

    fn begin(&mut self) {
        self.checking = true;
        self.text = "업데이트를 확인하는 중입니다…";
    }

    fn finish(&mut self, result: CheckResult<ReleaseCheck>) {
        self.checking = false;
        match result {
            Ok(ReleaseCheck::Staged(update)) => self.ready = Some(update),
            Ok(ReleaseCheck::Unchanged) => {}
            Ok(ReleaseCheck::Current) => {
                self.ready = None;
                self.text = "최신 버전을 사용하고 있습니다.";
            }
            Err(_) => {
                self.ready = None;
                self.text = "업데이트 확인 또는 검증을 완료하지 못했습니다.";
            }
        }
    }

    fn take_on_exit(&mut self, reason: ExitReason) -> Option<StagedUpdate> {
        if reason == ExitReason::TrayExit && !self.checking {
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
                        "업데이트 확인을 기다리는 중입니다.",
                    )
                }
                None => (
                    None,
                    "설치 프로그램으로 설치한 경우에만 자동 업데이트를 사용할 수 있습니다.",
                ),
            },
            Ok(None) => (None, "로컬 빌드라서 자동 업데이트를 사용하지 않습니다."),
            _ => (None, "이 빌드는 자동 업데이트를 사용하지 않습니다."),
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
            |_| "업데이트 상태를 알 수 없습니다.".into(),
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
        let cached = state.ready.as_ref().map(StagedUpdate::cache_entry);
        state.begin();
        drop(state);
        let worker_state = Arc::clone(&self.state);
        if std::thread::Builder::new()
            .name("handy-update".into())
            .spawn(move || {
                let result = request_update(&config, cached);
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
        if let Some(update) = update {
            if registered_installation().as_ref() != Some(&config.installation) {
                return Err("The registered installation changed before exit".into());
            }
            launch_staged(update, &config.current, &config.key, |path| {
                spawn_installer(path, &config.installation, &config.current).map(|_| ())
            })?;
        }
        Ok(())
    }
}

fn spawn_installer(path: &Path, installation: &Path, current: &Version) -> io::Result<Child> {
    let helper = unsafe {
        let process = GetCurrentProcess();
        let mut handle = HANDLE::default();
        DuplicateHandle(
            process,
            process,
            process,
            &mut handle,
            (PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE).0,
            false,
            DUPLICATE_HANDLE_OPTIONS(0),
        )
        .map_err(io::Error::other)?;
        OwnedHandle::from_raw_handle(handle.0)
    };
    let mut destination = OsString::from("/D=");
    destination.push(installation);
    Command::new(path)
        .arg("/S")
        .arg("/WAITHELPER")
        .arg(format!("/FROMVERSION={current}"))
        .stdin(Stdio::from(helper))
        .raw_arg(destination)
        .spawn()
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

impl StagedUpdate {
    fn cache_entry(&self) -> (Vec<u8>, PathBuf) {
        (self.manifest.clone(), self.installer.path().to_owned())
    }
}

#[derive(Deserialize)]
struct LatestRelease {
    tag_name: String,
    draft: bool,
    prerelease: bool,
}

fn request_update(
    config: &Config,
    cached: Option<(Vec<u8>, PathBuf)>,
) -> CheckResult<ReleaseCheck> {
    let tls = TlsConfig::builder()
        .provider(TlsProvider::NativeTls)
        .build();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .https_only(true)
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(900)))
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_per_read(Some(Duration::from_secs(30)))
        .user_agent("KorusHandyHotkeys")
        .build()
        .into();
    let response = agent
        .get(LATEST)
        .config()
        .timeout_global(Some(Duration::from_secs(25)))
        .build()
        .header("Accept", "application/vnd.github+json")
        .call()?;
    if response.status().as_u16() == 404 {
        return Ok(ReleaseCheck::Current);
    }
    if !response.status().is_success() {
        return Err("Release check did not succeed".into());
    }
    let latest = serde_json::from_slice(&read_limited(
        response.into_body().into_reader(),
        MAX_RELEASE_JSON,
    )?)?;
    stage_release(config, cached, latest, |tag, asset| {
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
    cached: Option<(Vec<u8>, PathBuf)>,
    latest: LatestRelease,
    fetch: impl Fn(&str, &str) -> CheckResult<Box<dyn Read>>,
) -> CheckResult<ReleaseCheck> {
    if latest.draft || latest.prerelease {
        return Ok(ReleaseCheck::Current);
    }
    let version = Version::parse(
        latest
            .tag_name
            .strip_prefix('v')
            .ok_or("Invalid release tag")?,
    )?;
    if version <= config.current || !version.pre.is_empty() || !version.build.is_empty() {
        return Ok(ReleaseCheck::Current);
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
    if let Some((previous, path)) = cached
        && previous == manifest
        && let Ok(installer) = File::open(path)
        && verified.verify_installer(installer).is_ok()
    {
        return Ok(ReleaseCheck::Unchanged);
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
    Ok(ReleaseCheck::Staged(StagedUpdate {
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
    let mut path = stage.installer.into_temp_path();
    let input = locked_installer(&path)?;
    verified.verify_installer(&input)?;
    launch(&path)?;
    drop(input);
    path.disable_cleanup(true);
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
            stage_release(&self.config, None, release(tag), |tag_received, asset| {
                assert_eq!(tag_received, tag);
                let bytes = match asset {
                    MANIFEST_NAME => &manifest,
                    SIGNATURE_NAME => &signature[..],
                    INSTALLER_NAME => download,
                    _ => panic!("unexpected asset"),
                };
                Ok(Box::new(Cursor::new(bytes.to_vec())))
            })
            .map(|result| match result {
                ReleaseCheck::Staged(update) => Some(update),
                _ => None,
            })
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
        for latest in [
            release("v0.9.0"),
            release("v1.0.0"),
            release("v2.0.0-rc.1"),
            LatestRelease {
                draft: true,
                ..release("v2.0.0")
            },
            LatestRelease {
                prerelease: true,
                ..release("v2.0.0")
            },
        ] {
            let result = stage_release(&fixture.config, None, latest, |_, _| {
                panic!("non-upgrade must not request assets")
            });
            assert!(matches!(result.unwrap(), ReleaseCheck::Current));
        }
        let result = stage_release(&fixture.config, None, release("v1.1.0"), |_, _| {
            Err(io::Error::other("synthetic offline").into())
        });
        assert!(!fixture.config.directory.exists());
        let mut state = UpdateState {
            checking: false,
            text: "Waiting",
            ready: None,
        };
        state.begin();
        assert!(state.status().starts_with("업데이트를 확인하는 중"));
        state.finish(result);
        assert!(!state.checking);
        assert!(state.status().contains("완료하지 못했습니다"));
        assert!(state.take_on_exit(ExitReason::TrayExit).is_none());
    }

    #[test]
    fn failed_recheck_clears_the_ready_notice_and_prevents_installation_on_exit() {
        let fixture = Fixture::new();
        let bytes = b"synthetic package";
        let mut state = UpdateState {
            checking: false,
            text: "Waiting",
            ready: fixture
                .stage("v1.1.0", Version::new(1, 1, 0), bytes, bytes)
                .unwrap(),
        };
        assert!(
            state
                .status()
                .contains("버전 1.1.0 업데이트가 준비되었습니다")
        );
        state.begin();
        state.finish(Err(io::Error::other("synthetic offline").into()));
        assert!(state.status().contains("완료하지 못했습니다"));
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
        assert!(
            state
                .status()
                .contains("버전 1.1.0 업데이트가 준비되었습니다")
        );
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
    fn daily_check_restores_a_truncated_installer_for_the_same_release() {
        let fixture = Fixture::new();
        let bytes = b"synthetic package";
        let ready = fixture
            .stage("v1.1.0", Version::new(1, 1, 0), bytes, bytes)
            .unwrap()
            .unwrap();
        ready.installer.as_file().set_len(0).unwrap();

        let check = stage_release(
            &fixture.config,
            Some(ready.cache_entry()),
            release("v1.1.0"),
            |_, asset| {
                let data = match asset {
                    MANIFEST_NAME => ready.manifest.clone(),
                    SIGNATURE_NAME => ready.signature.clone(),
                    INSTALLER_NAME => bytes.to_vec(),
                    _ => panic!("unexpected asset"),
                };
                Ok(Box::new(Cursor::new(data)))
            },
        )
        .unwrap();
        let ReleaseCheck::Staged(replacement) = check else {
            panic!("expected a fresh installer");
        };
        assert_eq!(fs::read(replacement.installer.path()).unwrap(), bytes);
    }

    #[test]
    fn a_released_package_can_be_retained_but_a_withdrawn_package_is_discarded() {
        let fixture = Fixture::new();
        let bytes = b"synthetic package";
        let ready = fixture
            .stage("v1.1.0", Version::new(1, 1, 0), bytes, bytes)
            .unwrap()
            .unwrap();
        let signature = ready.signature.clone();
        let manifest = ready.manifest.clone();
        let staged_path = ready.installer.path().to_owned();
        let mut state = UpdateState {
            checking: false,
            text: "Waiting",
            ready: Some(ready),
        };
        state.begin();
        assert!(state.take_on_exit(ExitReason::TrayExit).is_none());
        let check = stage_release(
            &fixture.config,
            state.ready.as_ref().map(StagedUpdate::cache_entry),
            release("v1.1.0"),
            |_, asset| {
                let bytes = match asset {
                    MANIFEST_NAME => &manifest,
                    SIGNATURE_NAME => &signature,
                    _ => panic!("unchanged package must not be downloaded again"),
                };
                Ok(Box::new(Cursor::new(bytes.clone())))
            },
        );
        state.finish(check);
        assert!(staged_path.exists());
        let check = stage_release(
            &fixture.config,
            state.ready.as_ref().map(StagedUpdate::cache_entry),
            release("v1.0.0"),
            |_, _| panic!("withdrawn package must not be requested"),
        );
        state.finish(check);
        assert!(!staged_path.exists());
        assert!(state.take_on_exit(ExitReason::TrayExit).is_none());
    }

    #[test]
    #[ignore = "uses a synthetic installer and parent control pipe"]
    fn hands_off_a_fixture_installer_with_the_native_process_handle() {
        let installer = PathBuf::from(std::env::var_os("KORUS_FIXTURE_SETUP").unwrap());
        let installation = PathBuf::from(std::env::var_os("KORUS_FIXTURE_INSTALLATION").unwrap());
        let version =
            Version::parse(&std::env::var("KORUS_FIXTURE_INSTALLED_VERSION").unwrap()).unwrap();
        let mut fixture = Fixture::new();
        fixture.config.directory = installer.parent().unwrap().join("ready");
        fixture.config.current = version.clone();
        let payload = fs::read(&installer).unwrap();
        let ready = fixture
            .stage("v0.7.1", Version::new(0, 7, 1), &payload, &payload)
            .unwrap()
            .unwrap();
        let mut child = None;
        launch_staged(ready, &version, &fixture.config.key, |path| {
            child = Some(spawn_installer(path, &installation, &version)?);
            Ok(())
        })
        .unwrap();
        let mut child = child.unwrap();
        assert!(child.try_wait().unwrap().is_none());
        println!("HANDOFF {}", child.id());
        io::stdout().flush().unwrap();
        let mut signal = String::new();
        io::stdin().read_line(&mut signal).unwrap();
        if signal.trim() == "abnormal" {
            std::process::exit(73);
        }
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
