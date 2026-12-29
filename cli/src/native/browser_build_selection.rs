//! Profile-scoped executable evidence. Discovery never opens a browser profile;
//! credential compatibility and profile readability need independent observation.
use super::*;
use agent_browser_service_model::BrowserProfileCatalogEntry;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct ExecutableEvidence {
    pub path: String,
    pub id: String,
    pub name: String,
    pub family: Option<String>,
    pub version: Option<String>,
    pub sha256: Option<String>,
    pub available: bool,
    #[serde(default)]
    pub native_binary: Option<bool>,
}
impl ExecutableEvidence {
    pub fn public(&self) -> Value {
        json!({"id":self.id,"name":self.name,"family":self.family,"version":self.version,
            "sha256":self.sha256,"available":self.available,"nativeBinary":self.native_binary,
            "familyEvidence":if self.version.is_some(){"version_output"}else{"filename_hint_or_unknown"}})
    }
}

fn native_binary(path: &Path) -> Option<bool> {
    #[cfg(target_os = "linux")]
    {
        let mut magic = [0; 4];
        Some(
            std::fs::File::open(path)
                .and_then(|mut file| file.read_exact(&mut magic))
                .is_ok()
                && magic == *b"\x7fELF",
        )
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = path;
        None
    }
}
pub(super) fn build_id(path: &str, sha256: &str) -> String {
    format!(
        "build:{:x}",
        Sha256::digest(format!("{path}\0{sha256}").as_bytes())
    )
}
/// Resolve the same explicit build selector used by owner-controlled recovery.
/// ChromiumQ always comes from its current ready manifest, never an old pin.
pub(super) fn launch_build_executable(build: &str) -> Result<PathBuf, String> {
    let path = match build {
        "stock_chrome" | "cdp_free_headed" => {
            let launcher = super::super::cdp::chrome::find_chrome()
                .ok_or("browser_build_executable_unavailable:stock_chrome")?
                .canonicalize()
                .map_err(|_| "browser_build_executable_unavailable:stock_chrome")?;
            let binary = launcher.parent().map(|parent| parent.join("chrome"));
            if launcher
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("google-chrome"))
                && binary.as_ref().is_some_and(|path| path.is_file())
            {
                binary.ok_or("browser_build_executable_unavailable:stock_chrome")?
            } else {
                launcher
            }
        }
        "chromiumQ" => {
            let flags = crate::flags::parse_flags(&["agent-browser".into()]);
            let manifest = flags
                .browser_build_manifest_status
                .get("chromiumQ")
                .filter(|status| status["ready"] == true)
                .ok_or("browser_build_manifest_unavailable:chromiumQ")?;
            PathBuf::from(required_string(manifest, "executablePath")?)
        }
        _ => return Err("browser_build_selector_unsupported".into()),
    };
    path.canonicalize()
        .map_err(|_| "browser_build_executable_unavailable".into())
}

fn candidate_paths(command: &Value, additional: &[String]) -> Result<Vec<PathBuf>, String> {
    let mut paths = std::collections::BTreeSet::new();
    if let Some(path) = optional_string(command, "executablePath") {
        if !Path::new(path).is_absolute() {
            return Err("browser_build_absolute_path_required".into());
        }
        paths.insert(PathBuf::from(path));
    } else {
        if let Ok(path) = launch_build_executable("chromiumQ") {
            paths.insert(path);
        }
        for path in additional {
            if Path::new(path).is_absolute() {
                paths.insert(PathBuf::from(path));
            }
        }
        if let Ok(path) = std::env::var("AGENT_BROWSER_EXECUTABLE_PATH") {
            if Path::new(&path).is_absolute() {
                paths.insert(PathBuf::from(path));
            }
        }
        if let Some(path) = crate::native::cdp::chrome::find_chrome() {
            paths.insert(path);
        }
        for path in [
            "/opt/google/chrome/chrome",
            "/opt/google/chrome-beta/chrome",
            "/opt/google/chrome-unstable/chrome",
            "/opt/brave.com/brave/brave",
            "/opt/brave.com/brave-beta/brave",
            "/opt/brave.com/brave-nightly/brave",
            "/usr/lib/brave-browser/brave",
            "/usr/lib/brave/brave",
            "/usr/lib64/brave-browser/brave",
            "/Applications/Brave Browser Beta.app/Contents/MacOS/Brave Browser Beta",
            "/Applications/Brave Browser Nightly.app/Contents/MacOS/Brave Browser Nightly",
            "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
            "/usr/lib/chromium/chromium",
            "/usr/lib/chromium-browser/chromium-browser",
            // Inspect the native executable directly. The snap launcher can
            // change desktop settings and is never a discovery probe.
            "/snap/chromium/current/usr/lib/chromium-browser/chrome",
        ] {
            if Path::new(path).is_file() {
                paths.insert(PathBuf::from(path));
            }
        }
        #[cfg(windows)]
        for root in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"]
            .into_iter()
            .filter_map(std::env::var_os)
        {
            for channel in [
                "Brave-Browser",
                "Brave-Browser-Beta",
                "Brave-Browser-Nightly",
            ] {
                let path = PathBuf::from(&root)
                    .join("BraveSoftware")
                    .join(channel)
                    .join("Application")
                    .join("brave.exe");
                if path.is_file() {
                    paths.insert(path);
                }
            }
        }
    }
    Ok(paths
        .into_iter()
        .map(|path| path.canonicalize().unwrap_or(path))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect())
}
/// Offer the existing explicit owner recovery route without changing profile
/// data, retired task identity, launch custody or the selected browser.
fn missing_browser_recovery(
    profile: &BrowserProfileCatalogEntry,
    pin: Option<&ExecutableEvidence>,
    builds: &[ExecutableEvidence],
) -> Value {
    if pin.is_none_or(|pin| Path::new(&pin.path).is_file()) {
        return Value::Null;
    }
    let mut options = Vec::new();
    if profile.kind == agent_browser_service_model::BrowserProfileKind::Named {
        for build in ["chromiumQ", "stock_chrome"] {
            let Ok(path) = launch_build_executable(build) else {
                continue;
            };
            let Some(evidence) = builds.iter().find(|row| {
                Path::new(&row.path) == path && row.available && row.native_binary == Some(true)
            }) else {
                continue;
            };
            let session = format!(
                "browser-recovery-{:x}",
                Sha256::digest(profile.id.as_bytes())
            );
            options.push(json!({"browserBuild":build,"buildId":evidence.id,
                "cli":{"executable":"agent-browser","arguments":["remote-view","open","about:blank",
                "--runtime-profile",profile.id,"--browser-build",build,"--session-name",session,
                "--service-name","agent-browser","--agent-name","browser-recovery",
                "--task-name","Recover selected browser","--origin-kind","agent","--json"]}}));
        }
    }
    json!({"reason":"selected_executable_missing","requiresExplicitSelection":true,
        "browserEffects":"none","options":options,
        "continuation":"Inspect the original launch outcome, choose an installed build, then continue retained tasks. Never replay uncertain website actions."})
}

pub(super) fn compatibility(
    profile_version: Option<&str>,
    source_family: Option<&str>,
    build: &ExecutableEvidence,
) -> Value {
    let major = |value: Option<&str>| {
        value
            .and_then(|version| version.split('.').next())
            .and_then(|part| part.parse::<u32>().ok())
    };
    let relation = match (major(profile_version), major(build.version.as_deref())) {
        (Some(profile), Some(target)) if target < profile => "older_major",
        (Some(profile), Some(target)) if target > profile => "newer_major",
        (Some(_), Some(_)) => "same_major_unverified_storage",
        _ => "unverified",
    };
    json!({"profileDataVersion":profile_version,"versionRelation":relation,"familyRelation":match(source_family,build.family.as_deref()){(Some(source),Some(target)) if source!=target=>"different",(Some(_),Some(_))=>"same_family_unverified_storage",_=>"unverified"},"familyPolicy":"advisory","storageFormat":"unverified","credentialStorage":"unverified","authenticationContinuity":"unverified","profileDataReadable":"unverified","options":["duplicate_and_test","choose_another_build","confirmed_original_profile_attempt","cancel"]})
}

pub(super) fn executable_digest(path: &Path) -> Result<String, String> {
    let mut file = std::fs::File::open(path).map_err(|_| "browser_build_unavailable")?;
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 65536];
    loop {
        let count = file
            .read(&mut buffer)
            .map_err(|_| "browser_build_unreadable")?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
    }
    Ok(format!("{:x}", hash.finalize()))
}
fn numeric_version(value: &str) -> Option<String> {
    let value = value.trim();
    if value.len() > 64 {
        return None;
    }
    let parts: Vec<_> = value.split('.').collect();
    (parts.len() >= 2
        && parts.len() <= 5
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.parse::<u32>().is_ok()))
    .then(|| value.to_owned())
}
#[cfg(unix)]
fn version_output(path: &Path) -> Option<(String, String)> {
    use std::os::unix::{
        fs::{DirBuilderExt, PermissionsExt},
        process::CommandExt,
    };
    use std::process::{Command, Stdio};
    // WSL can start a Windows GUI even for --version. Its process is outside
    // the Unix probe group and cannot use the private Linux profile path.
    #[cfg(target_os = "linux")]
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        return None;
    }

    let root = std::env::temp_dir().join(format!(
        "agent-browser-build-probe-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::DirBuilder::new().mode(0o700).create(&root).ok()?;
    struct Guard(PathBuf);
    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _guard = Guard(root.clone());
    let output_path = root.join("version.txt");
    let output = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&output_path)
        .ok()?;
    output
        .set_permissions(std::fs::Permissions::from_mode(0o600))
        .ok()?;
    let mut command = Command::new(path);
    command
        .arg("--version")
        .arg(format!(
            "--user-data-dir={}",
            root.join("profile").display()
        ))
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .env("HOME", &root)
        .env("XDG_CONFIG_HOME", &root)
        .env("XDG_CACHE_HOME", &root)
        .env("XDG_DATA_HOME", &root)
        .env("XDG_RUNTIME_DIR", &root)
        .env_remove("DISPLAY")
        .env_remove("XAUTHORITY")
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .stdin(Stdio::null())
        .stdout(output)
        .stderr(Stdio::null())
        .process_group(0);
    let mut child = command.spawn().ok()?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                break;
            }
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(10))
            }
            Ok(None) => {
                // The unreaped leader reserves this newly created process group.
                unsafe {
                    libc::kill(-(child.id() as i32), libc::SIGKILL);
                }
                let _ = child.wait();
                return None;
            }
            Err(_) => return None,
        }
    }
    let mut text = String::new();
    std::fs::File::open(output_path)
        .ok()?
        .take(4096)
        .read_to_string(&mut text)
        .ok()?;
    let family = if text.starts_with("Google Chrome for Testing ")
        || text.starts_with("Chrome for Testing ")
    {
        "chrome_for_testing"
    } else if text.starts_with("Brave Browser ") {
        "brave"
    } else if text.starts_with("Chromium ") {
        "chromium"
    } else if text.starts_with("Google Chrome ") {
        "chrome"
    } else {
        return None;
    };
    let version = text.split_whitespace().find_map(numeric_version)?;
    Some((family.into(), version))
}
#[cfg(not(unix))]
fn version_output(_: &Path) -> Option<(String, String)> {
    None
}

#[cfg(windows)]
fn windows_testing_brand(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW};
    let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut handle = 0;
    // The filename buffer is null-terminated and both Windows calls use the
    // resource size returned for this executable. The browser is never run.
    let size = unsafe { GetFileVersionInfoSizeW(name.as_ptr(), &mut handle) };
    if size == 0 || size > 1024 * 1024 {
        return false;
    }
    let mut resource = vec![0u8; size as usize];
    if unsafe { GetFileVersionInfoW(name.as_ptr(), 0, size, resource.as_mut_ptr().cast()) } == 0 {
        return false;
    }
    let brand: Vec<u8> = "Chrome for Testing"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    resource.windows(brand.len()).any(|bytes| bytes == brand)
}

fn retired_testing_path(hint: &str) -> bool {
    hint.contains("/.agent-browser/browsers/chrome-")
        || hint.contains("/puppeteer/chrome/")
        || hint.contains("chrome-for-testing")
        || hint.contains("chrome_for_testing")
        || hint.contains("chrome for testing")
}

/// Refuse the retired browser before spawning it or closing a mode-switch source.
pub(crate) fn reject_testing_chrome(path: &Path) -> Result<(), String> {
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let hint = path
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    let testing_brand = || {
        path.is_file()
            && (native_binary(&path) == Some(true)
                || path.file_name().is_some_and(|name| {
                    name.to_string_lossy()
                        .to_ascii_lowercase()
                        .contains("chrome")
                }))
            && version_output(&path).is_some_and(|(family, _)| family == "chrome_for_testing")
    };
    #[cfg(windows)]
    let testing_resource = || windows_testing_brand(&path);
    #[cfg(not(windows))]
    let testing_resource = || false;
    if retired_testing_path(&hint) || testing_brand() || testing_resource() {
        return Err("chrome_for_testing_unsupported: select Stock Google Chrome or a configured Chromium StealthCDP build".into());
    }
    Ok(())
}

pub(super) fn inspect_executable(path: &Path) -> ExecutableEvidence {
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let hint = path
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    let family = if retired_testing_path(&hint) {
        Some("chrome_for_testing".into())
    } else if hint.contains("brave") {
        Some("brave".into())
    } else if hint.contains("chromium") {
        Some("chromium".into())
    } else if hint.contains("chrome") {
        Some("chrome".into())
    } else {
        None
    };
    let executable = path.is_absolute() && path.is_file() && {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            path.metadata()
                .is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
        }
        #[cfg(not(unix))]
        {
            true
        }
    };
    let sha256 = executable.then(|| executable_digest(&path).ok()).flatten();
    // Unknown programs are not executed merely to discover their identity.
    let observed = (executable && family.is_some())
        .then(|| version_output(&path))
        .flatten();
    let version = observed.as_ref().map(|(_, v)| v.clone());
    let family = if family.as_deref() == Some("chrome_for_testing") {
        family
    } else {
        observed.map(|(f, _)| f).or(family)
    };
    let retired = family.as_deref() == Some("chrome_for_testing");
    let stable = sha256
        .as_ref()
        .is_none_or(|digest| executable_digest(&path).as_ref() == Ok(digest));
    let path = path.to_string_lossy().into_owned();
    let id = format!(
        "build:{:x}",
        Sha256::digest(
            format!("{path}\0{}", sha256.as_deref().unwrap_or("unavailable")).as_bytes()
        )
    );
    let native_binary = native_binary(Path::new(&path));
    ExecutableEvidence {
        path,
        id,
        name,
        family,
        version,
        available: !retired && executable && sha256.is_some() && stable,
        native_binary,
        sha256,
    }
}
pub(super) fn profile_data_version(profile: &BrowserProfileCatalogEntry) -> Option<String> {
    let file = std::fs::File::open(Path::new(&profile.user_data_dir).join("Last Version")).ok()?;
    let mut text = String::new();
    file.take(128).read_to_string(&mut text).ok()?;
    numeric_version(&text)
}
impl<P: BrowserSessionPersistence, E: BrowserSessionEffects + ManagedBrowserCommandEffects>
    BrowserSessionHost<P, E>
{
    fn running_profile_build_paths(
        &self,
        state: &BrowserSessionState,
        profile_id: &str,
    ) -> Vec<String> {
        use agent_browser_service_model::BrowserLaunchCustodyStore;
        let mut paths = Vec::new();
        let mut store = self
            .persistence
            .runtime_database_path()
            .ok()
            .and_then(|path| BrowserSessionSqliteStore::open_read_only(&path).ok());
        for browser in state
            .browsers
            .values()
            .filter(|browser| browser.profile_id == profile_id)
        {
            let process = state
                .app_browser_attachments
                .get(&browser.id)
                .map(|attached| attached.request.process.clone())
                .or_else(|| {
                    store.as_mut().and_then(|store| {
                        store
                            .published_launch_process_identity(browser)
                            .ok()
                            .flatten()
                    })
                });
            if let Some(path) = process.and_then(|process| process.executable_path) {
                paths.push(path);
            }
        }
        paths
    }
    pub(super) fn requested_profile_build(
        &self,
        command: &Value,
        profile_id: &str,
    ) -> Result<Option<ExecutableEvidence>, String> {
        let extra = if optional_string(command, "executablePath").is_some() {
            vec![]
        } else {
            let state = self.persistence.load_session_state()?;
            let mut paths = self.running_profile_build_paths(&state, profile_id);
            paths.extend(state.profile_executables.get(profile_id).cloned());
            paths
        };
        requested_build(command, &extra)
    }
    pub(crate) fn browser_build_select(&mut self, command: &Value) -> Result<Value, String> {
        let choice = optional_string(command, "choice").unwrap_or("inspect");
        if choice == "open_selected" {
            return self.open_selected_build(command);
        }
        if choice == "select_for_next_launch" {
            return self.select_offline_build(command);
        }
        if choice != "inspect" {
            return Err("browser_build_choice_unsupported".into());
        }
        let (state, catalog) = self.persistence.load_owner_snapshot()?;
        let task = optional_string(command, "sessionId")
            .map(|id| state.sessions.get(id).ok_or("browser_build_task_missing"))
            .transpose()?;
        let profile_id = optional_string(command, "profileId")
            .or_else(|| task.map(|t| t.profile_id.as_str()))
            .ok_or("browser_build_profile_required")?;
        if task.is_some_and(|t| {
            t.profile_id != profile_id
                || optional_string(command, "sessionName").is_some_and(|n| n != t.name)
        }) {
            return Err("browser_build_task_profile_conflict".into());
        }
        let profile = catalog
            .profiles
            .get(profile_id)
            .or_else(|| {
                state
                    .disposable_profiles
                    .get(profile_id)
                    .map(|p| &p.profile)
            })
            .ok_or("browser_build_profile_missing")?;
        let running_paths = self.running_profile_build_paths(&state, profile_id);
        let mut extra = running_paths.clone();
        extra.extend(state.profile_executables.get(profile_id).cloned());
        let paths = candidate_paths(command, &extra)?;
        let rows = paths
            .into_iter()
            .map(|path| inventory_executable(&path))
            .collect::<Vec<_>>();
        let pin = state.profile_executables.get(profile_id).map(|path| {
            rows.iter()
                .find(|row| Path::new(&row.path) == Path::new(path))
                .cloned()
                .unwrap_or_else(|| inspect_executable(Path::new(path)))
        });
        let running_builds: Vec<Value> = rows
            .iter()
            .filter(|row| {
                running_paths.iter().any(|path| {
                    Path::new(path)
                        .canonicalize()
                        .unwrap_or_else(|_| PathBuf::from(path))
                        == Path::new(&row.path)
                })
            })
            .map(ExecutableEvidence::public)
            .collect();
        let recovery = missing_browser_recovery(profile, pin.as_ref(), &rows);
        let profile_version = profile_data_version(profile);
        let source_family = pin.as_ref().and_then(|pin| pin.family.as_deref());
        let available = rows
            .iter()
            .filter(|row| row.family.as_deref() != Some("chrome_for_testing"))
            .map(|row| {
                let mut value = row.public();
                value["selection"] = json!({"buildId":row.id,"expectedSha256":row.sha256});
                value["source"] = json!(if pin.as_ref().is_some_and(|pin| pin.id == row.id) {
                    "profile_pin"
                } else {
                    "installed_or_configured"
                });
                value["compatibility"] =
                    compatibility(profile_version.as_deref(), source_family, row);
                value
            })
            .collect::<Vec<_>>();
        let current_selection = if let Some(pin) = &pin {
            BrowserSessionSqliteStore::open_read_only(&self.persistence.runtime_database_path()?)?
                .current_profile_build_selection(
                profile_id,
                &pin.id,
                if profile.manual_login_url.is_some() {
                    "cdp_free"
                } else {
                    "cdp"
                },
            )?
        } else {
            None
        };
        let mut profile_tabs = std::collections::BTreeMap::<&str, Vec<String>>::new();
        for tab in state.tabs.values().filter(|tab| {
            state
                .browsers
                .get(&tab.browser_id)
                .is_some_and(|browser| browser.profile_id == profile_id)
        }) {
            let titles = profile_tabs.entry(&tab.session_id).or_default();
            let label = state.tab_metadata.get(&tab.id).and_then(|metadata| {
                metadata
                    .task_name
                    .as_deref()
                    .or(metadata.purpose.as_deref())
            });
            titles.push(
                label
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("Tab {}", titles.len() + 1)),
            );
        }
        // The owner stores logical tasks across restarts. A matching
        // process alone cannot demonstrate that a recorded target still exists.
        let store = self
            .persistence
            .runtime_database_path()
            .ok()
            .and_then(|path| BrowserSessionSqliteStore::open_read_only(&path).ok());
        let evidence: std::collections::BTreeMap<_, _> = state
            .browsers
            .values()
            .filter(|browser| browser.profile_id == profile_id)
            .map(|browser| {
                let status = if state.idle_closed_browsers.contains_key(&browser.id) {
                    "idle_closed"
                } else {
                    match store
                        .as_ref()
                        .and_then(|db| db.original_browser_identity(&state, browser))
                        .and_then(|identity| {
                            crate::process_identity::recorded_process_is_running(&identity).ok()
                        }) {
                        Some(true) => "original_process_present",
                        Some(false) => "original_process_absent",
                        None => "unverified",
                    }
                };
                (browser.id.as_str(), status)
            })
            .collect();
        let active_tasks = state
            .sessions
            .values()
            .filter(|task| task.profile_id == profile_id)
            .map(|task| {
                let tabs=profile_tabs.get(task.id.as_str()).map(Vec::as_slice).unwrap_or_default();
                json!({"id":task.id,"name":task.name,"browserId":task.browser_id,"tabCount":tabs.len(),"tabLabels":tabs,"processEvidence":evidence.get(task.browser_id.as_str()).copied().unwrap_or("unverified"),"targetEvidence":"unverified"})
            })
            .collect::<Vec<_>>();
        Ok(
            json!({"schemaVersion":"agent-browser.build-selection.v1","profileId":profile.id,"profileName":profile.name,
            "profileDataVersion":profile_version,"profileKind":profile.kind,"nextLaunchMode":if profile.manual_login_url.is_some(){"cdp_free"}else{"cdp"},"nextLaunchBuild":pin.as_ref().map(ExecutableEvidence::public),"recovery":recovery,"currentSelectionOperationId":current_selection,"activeTasks":active_tasks,"activeOperationId":state.profile_operation_ids.get(profile_id),"credentialStorage":"unverified","profileDataReadable":"unverified",
            "availableBuilds":available,"runningBuilds":running_builds,"observedAtMs":current_unix_ms(),
            "warning":"A build change may migrate profile data or lose login. Previous executable selection does not restore profile bytes."}),
        )
    }
    fn select_offline_build(&mut self, command: &Value) -> Result<Value, String> {
        let operation_id = required_string(command, "operationId")?;
        if operation_id.len() > 128 {
            return Err("browser_build_operation_id_invalid".into());
        }
        let profile_id = required_string(command, "profileId")?;
        let executable = optional_string(command, "executablePath");
        let requested_id = optional_string(command, "buildId");
        if executable.is_none() && requested_id.is_none() {
            return Err("browser_build_selection_required".into());
        }
        let mode = required_string(command, "mode")?;
        if !matches!(mode, "cdp" | "cdp_free") {
            return Err("browser_build_mode_invalid".into());
        }
        if executable.is_some_and(|path| !Path::new(path).is_absolute()) {
            return Err("browser_build_absolute_path_required".into());
        }
        if command["ownerConfirmed"] != true {
            return Err("browser_build_owner_confirmation_required:review migration and login risk; duplicate-and-test, choose another build or cancel".into());
        }
        let expected_sha = required_string(command, "expectedSha256")?;
        let mut intent_value = json!({"profileId":profile_id,"mode":mode,"sha256":expected_sha});
        if let Some(path) = executable {
            intent_value["executablePath"] = json!(path);
        }
        if let Some(id) = requested_id {
            intent_value["buildId"] = json!(id);
        }
        let intent =
            serde_json::to_string(&intent_value).map_err(|_| "browser_build_intent_invalid")?;
        let database = self.persistence.runtime_database_path()?;
        let retained = BrowserSessionSqliteStore::open_read_only(&database)?
            .profile_build_selection_receipt(operation_id, &intent)?;
        if let Some(receipt) = retained {
            return Ok(receipt);
        }
        let (state, catalog) = self.persistence.load_owner_snapshot()?;
        let profile = catalog
            .profiles
            .get(profile_id)
            .or_else(|| {
                state
                    .disposable_profiles
                    .get(profile_id)
                    .map(|p| &p.profile)
            })
            .ok_or("browser_build_profile_missing")?;
        let selected = self
            .requested_profile_build(command, profile_id)?
            .ok_or("browser_build_selection_required")?;
        let mut store = BrowserSessionSqliteStore::open(
            database.parent().ok_or("browser_build_store_unavailable")?,
        )?;
        let receipt = store.select_profile_build(
            super::super::browser_session_store::profile_build::ProfileBuildSelection {
                operation_id,
                profile,
                expected_pin: state
                    .profile_executables
                    .get(profile_id)
                    .map(String::as_str),
                intent: &intent,
                executable: &selected.path,
                mode,
                public_build: selected.public(),
            },
            || {
                if executable_digest(Path::new(&selected.path))?.as_str() != expected_sha {
                    return Err(
                        "browser_build_changed:inspect and confirm the current build".into(),
                    );
                }
                Ok(())
            },
        )?;
        let (state, catalog) = self.persistence.load_owner_snapshot()?;
        self.persisted_state = state.clone();
        self.state = state;
        self.catalog = catalog;
        Ok(receipt)
    }
}

/// Review exact executable bytes without asserting profile or credential portability.
pub(super) fn requested_build(
    command: &Value,
    additional: &[String],
) -> Result<Option<ExecutableEvidence>, String> {
    let requested_id = optional_string(command, "buildId");
    if optional_string(command, "executablePath").is_none() && requested_id.is_none() {
        return Ok(None);
    }
    let expected = required_string(command, "expectedSha256")?;
    let path = candidate_paths(command, additional)?
        .into_iter()
        .find(|path| {
            requested_id.is_none_or(|id| build_id(&path.to_string_lossy(), expected) == id)
        })
        .ok_or("browser_build_unavailable:refresh discovery or choose another build")?;
    let selected = inspect_executable(&path);
    if !selected.available {
        return Err("browser_build_unavailable:choose another build or cancel".into());
    }
    if selected.sha256.as_deref() != Some(expected) {
        return Err("browser_build_changed:inspect and confirm the current build".into());
    }
    if selected.native_binary == Some(false) {
        return Err(
            "browser_build_launcher_unverified:select the actual browser executable".into(),
        );
    }
    Ok(Some(selected))
}
/// Verify before close and launch. Confirmation never substitutes for file evidence.
pub(super) fn verify_build(path: &str, expected: Option<&str>) -> Result<(), String> {
    reject_testing_chrome(Path::new(path))?;
    let Some(expected) = expected else {
        return Ok(());
    };
    let path = Path::new(path);
    if native_binary(path) == Some(false) {
        return Err(
            "browser_build_launcher_unverified:select the actual browser executable".into(),
        );
    }
    let executable = path.is_file() && {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            path.metadata()
                .is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
        }
        #[cfg(not(unix))]
        {
            true
        }
    };
    if !executable {
        return Err("browser_build_unavailable:choose another build or cancel".into());
    }
    if executable_digest(path)?.as_str() != expected {
        return Err("browser_build_changed:choose another build and review again".into());
    }
    Ok(())
}

/// Inventory is descriptive. Reuse an observation while the host file identity
/// is unchanged. Opening a selected build still verifies its bytes at the owner.
pub(super) fn inventory_executable(path: &Path) -> ExecutableEvidence {
    #[cfg(unix)]
    {
        use std::collections::HashMap;
        use std::os::unix::fs::MetadataExt;
        use std::sync::{LazyLock, Mutex};
        type Stamp = (u64, u64, u64, i64, i64);
        type Observations = HashMap<PathBuf, (Stamp, ExecutableEvidence)>;
        static CACHE: LazyLock<Mutex<Observations>> = LazyLock::new(|| Mutex::new(HashMap::new()));
        let stamp = |meta: std::fs::Metadata| {
            (
                meta.dev(),
                meta.ino(),
                meta.size(),
                meta.ctime(),
                meta.ctime_nsec(),
            )
        };
        let before = path.metadata().ok().map(stamp);
        if let Some((_, evidence)) = CACHE
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(path)
            .filter(|(saved, _)| Some(*saved) == before)
        {
            return evidence.clone();
        }
        let evidence = inspect_executable(path);
        if let Some(key) = before.filter(|key| path.metadata().ok().map(stamp) == Some(*key)) {
            let mut cache = CACHE.lock().unwrap_or_else(|p| p.into_inner());
            if cache.len() >= 128 && !cache.contains_key(path) {
                cache.clear();
            }
            cache.insert(path.to_owned(), (key, evidence.clone()));
        }
        evidence
    }
    #[cfg(not(unix))]
    inspect_executable(path)
}

/// Browse one directory or inspect one operator-selected executable on the browser host.
pub(crate) fn custom_build_path(path: &str, browse: bool) -> Result<Value, String> {
    let path = Path::new(path);
    if !path.is_absolute() {
        return Err("Enter an absolute path on the browser host.".into());
    }
    if browse {
        let mut entries = Vec::new();
        for entry in std::fs::read_dir(path)
            .map_err(|_| "Cannot open this folder. Choose another location.")?
            .flatten()
        {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let Ok(meta) = entry.path().metadata() else {
                continue;
            };
            if !meta.is_dir() {
                if !meta.is_file() {
                    continue;
                }
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    if meta.permissions().mode() & 0o111 == 0 {
                        continue;
                    }
                }
            }
            entries.push((!meta.is_dir(), name));
        }
        entries.sort();
        return Ok(
            json!({"directory":path,"parent":path.parent(),"entries":entries.into_iter().map(|(file,name)|json!({"name":name,"path":path.join(&name),"directory":!file})).collect::<Vec<_>>()}),
        );
    }
    if !path.is_file() || native_binary(path) == Some(false) {
        return Err("Choose a native browser executable in its installation folder.".into());
    }
    let row = inventory_executable(path);
    if !row.available
        || row.version.is_none()
        || !matches!(row.family.as_deref(), Some("chrome" | "chromium" | "brave"))
    {
        return Err(
            "Could not identify this browser and version. Choose another executable.".into(),
        );
    }
    let mut build = row.public();
    build["selection"] =
        json!({"buildId":row.id,"expectedSha256":row.sha256,"executablePath":row.path});
    Ok(json!({"build":build}))
}

/// Installed native browser choices. Script launchers are aliases and must
/// never be executed to populate this list.
pub(crate) fn workspace_builds() -> Result<Vec<Value>, String> {
    let chromium_q = launch_build_executable("chromiumQ").ok();
    // The isolated launcher HTTP child inventories its compiled fixture.
    // Keep the real executable inspection, version probe and digest checks.
    #[cfg(all(test, target_os = "linux"))]
    let request = if std::env::var_os("P300_LAUNCH_HTTP_CHILD").is_some() {
        let root = std::env::var_os("HOME").ok_or("launcher_fixture_home_missing")?;
        json!({"executablePath": PathBuf::from(root).join("custom-chromium")})
    } else {
        json!({})
    };
    #[cfg(not(all(test, target_os = "linux")))]
    let request = json!({});
    Ok(candidate_paths(&request, &[])?
        .into_iter()
        .filter(|path| native_binary(path) != Some(false))
        .map(|path| inventory_executable(&path))
        .filter(|row| {
            row.available && matches!(row.family.as_deref(), Some("chrome" | "chromium" | "brave"))
        })
        .map(|row| {
            let mut public = row.public();
            if chromium_q.as_deref() == Some(Path::new(&row.path)) {
                public["product"] = json!("chromiumQ");
            }
            public["selection"] = json!({"buildId":row.id,"expectedSha256":row.sha256});
            public
        })
        .collect())
}

#[cfg(all(test, unix))]
mod testing_brand_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn picker_inventory_rechecks_replaced_or_missing_executables() {
        let root = std::env::temp_dir().join(format!("picker-brave-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("brave");
        let install = |version: &str| {
            let staged = root.join("next");
            std::fs::write(
                &staged,
                format!("#!/bin/sh\necho 'Brave Browser {version}'\n"),
            )
            .unwrap();
            std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o700)).unwrap();
            std::fs::rename(&staged, &path).unwrap();
        };
        install("157.1.99.57");
        let first = inventory_executable(&path);
        assert_eq!(first.family.as_deref(), Some("brave"));
        assert_eq!(first.version.as_deref(), Some("157.1.99.57"));
        assert_eq!(inventory_executable(&path).id, first.id);
        install("158.1.99.57");
        let next = inventory_executable(&path);
        assert_eq!(next.version.as_deref(), Some("158.1.99.57"));
        assert_ne!(next.id, first.id);
        std::fs::remove_file(&path).unwrap();
        assert!(!inventory_executable(&path).available);
        std::fs::remove_dir(&root).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn windows_executable_is_never_started_for_a_unix_version_probe() {
        let root = std::env::temp_dir().join(format!("probe-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let marker = root.join("started");
        for name in ["chrome.exe", "chrome.EXE"] {
            let executable = root.join(name);
            std::fs::write(
                &executable,
                "#!/bin/sh\n: > \"${0%/*}/started\"\necho 'Chromium 123.4'\n",
            )
            .unwrap();
            std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
            let evidence = inspect_executable(&executable);
            assert!(!marker.exists(), "inventory launched {name}");
            assert!(evidence.version.is_none());
            reject_testing_chrome(&executable).unwrap();
            assert!(!marker.exists(), "brand check launched {name}");
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn testing_brand_is_distinct_from_supported_chrome() {
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let root =
            std::env::temp_dir().join(format!("browser-testing-brand-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let _cleanup = Cleanup(root.clone());
        let executable = root.join("chrome");
        for brand in ["Google Chrome for Testing", "Chrome for Testing"] {
            std::fs::write(
                &executable,
                format!("#!/bin/sh\nprintf '%s\\n' '{brand} 157.0.8103.78'\n"),
            )
            .unwrap();
            std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
            let evidence = inspect_executable(&executable);
            assert!(reject_testing_chrome(&executable)
                .unwrap_err()
                .starts_with("chrome_for_testing_unsupported:"));
            assert!(!evidence.available, "retired builds must not be offered");
            assert!(verify_build(executable.to_str().unwrap(), None).is_err());
            assert_eq!(evidence.version.as_deref(), Some("157.0.8103.78"));
            assert_eq!(
                evidence.family.as_deref(),
                Some("chrome_for_testing"),
                "testing brands must not enter supported Chrome choices"
            );
        }
    }
}
