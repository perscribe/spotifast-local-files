//! Updates from one version to the next, for real: a release signed with a
//! key made up here is served from this computer, and copies of this very
//! program download it, install it and start as the new version, or don't.
//!
//! The copies stand in for Spotifast. They open no window, read no settings
//! but a file of their own and reach nothing but the local feed, but they check, download, install
//! at the next start and confirm the start through `spotifast::updates` and
//! fastframe-update as the app does, with its [`updates::CONFIG`] but for
//! the version and the key. What a copy is, its version included, is
//! written at its end ([`Copy`]).
//!
//! Portable copies are updated here, in the temporary folder. An installed
//! one needs the Windows package, so `packaging/windows/test-msi.py` runs
//! this program for that when `UPDATE_DRILL` holds its path.

#[cfg(not(all(windows, target_arch = "x86_64")))]
fn main() {
    println!("the mod releases for 64-bit Windows only: nothing to update here");
}

#[cfg(all(windows, target_arch = "x86_64"))]
fn main() {
    drill::main();
}

#[cfg(all(windows, target_arch = "x86_64"))]
mod drill {
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Write};
    use std::net::{TcpListener, TcpStream};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use fastframe_update::{ReqwestTransport, UpdateConfig};
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use serde::{Deserialize, Serialize};
    use sha2::{Digest, Sha256};
    use spotifast::settings::Settings;
    use spotifast::updates::{self, Offer, Source, Updater, policy};

    /// Where the copies write what they did, a line each. Their settings are
    /// beside it.
    const LOG: &str = "SPOTIFAST_UPDATE_DRILL_LOG";
    const OLD: &str = "1.0.0";
    const NEW: &str = "1.0.1";
    const LATER: &str = "1.0.2";
    const STAGING: &str = ".spotifast-local-files-update-";

    /// What a copy is. Its JSON, that text's length and [`Copy::END`] follow
    /// the program, where Windows ignores them.
    #[derive(Clone, Debug, Serialize, Deserialize)]
    struct Copy {
        version: String,
        /// The public key it trusts.
        key: String,
        /// The Windows package that installs it, the name `updates::CONFIG`
        /// has in the app.
        name: String,
        /// Answers `--version` and otherwise stops, as a release that can't
        /// open its window would.
        broken: bool,
    }

    impl Copy {
        const END: &[u8] = b"DRILLEND";

        fn read(program: &[u8]) -> Option<Self> {
            let rest = program.strip_suffix(Self::END)?;
            let (rest, length) = rest.split_last_chunk::<4>()?;
            let start = rest
                .len()
                .checked_sub(u32::from_le_bytes(*length) as usize)?;
            serde_json::from_slice(&rest[start..]).ok()
        }

        /// This program as this copy.
        fn program(&self) -> Vec<u8> {
            let mut program = std::fs::read(std::env::current_exe().unwrap()).unwrap();
            set_file_version(&mut program, &self.version);
            let text = serde_json::to_vec(self).unwrap();
            program.extend_from_slice(&text);
            program.extend_from_slice(&(text.len() as u32).to_le_bytes());
            program.extend_from_slice(Self::END);
            program
        }

        fn config(&self) -> UpdateConfig {
            UpdateConfig {
                current_version: self.version.clone().leak(),
                publisher_key: Some(self.key.clone().leak()),
                app_name: self.name.clone().leak(),
                ..updates::CONFIG
            }
        }
    }

    /// Puts `version` in the version resource build.rs gave this program,
    /// which Windows Installer and build-msi.py read.
    fn set_file_version(program: &mut [u8], version: &str) {
        // The start of VS_FIXEDFILEINFO: its signature and structure version.
        let start = [0xbd, 0x04, 0xef, 0xfe, 0, 0, 1, 0];
        let at: Vec<usize> = program
            .windows(start.len())
            .enumerate()
            .filter_map(|(at, bytes)| (bytes == start).then_some(at + start.len()))
            .collect();
        let mut numbers = version.split('.').map(|part| part.parse::<u16>().unwrap());
        let mut next = || numbers.next().unwrap_or(0).to_le_bytes();
        let (major, minor, patch) = (next(), next(), next());
        // Two pairs of 16-bit numbers, the higher one second in each.
        let bytes = [minor, major, [0, 0], patch].concat();
        for at in at {
            for at in [at, at + 8] {
                program[at..at + 8].copy_from_slice(&bytes);
            }
        }
    }

    pub(super) fn main() {
        let program = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        if let Some(copy) = Copy::read(&program) {
            return run_copy(&copy);
        }
        let arguments: Vec<String> = std::env::args().skip(1).collect();
        let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
        match arguments[..] {
            // For packaging/windows/test-msi.py.
            ["write", program, version, name, broken] => {
                let copy = Copy {
                    version: version.into(),
                    name: name.into(),
                    broken: broken == "broken",
                    ..Copy::portable(version)
                };
                std::fs::write(program, copy.program()).unwrap();
            }
            ["installed", program, package, expected] => {
                installed(Path::new(program), Path::new(package), expected);
            }
            _ => portable(),
        }
    }

    /// What Spotifast does about updates from its start to its end, with the
    /// arguments `run FEED AUTOMATIC NEWEST_RUN`. AUTOMATIC is `on` or `off`,
    /// or `click` for a person who clicks Download update.
    fn run_copy(copy: &Copy) {
        let config = copy.config();
        let launch = fastframe_update::intercept(&config);
        let arguments: Vec<String> = launch
            .arguments
            .iter()
            .skip(1)
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect();
        let version = &copy.version;
        if arguments == ["--version"] {
            return println!("spotifast {version}");
        }
        if copy.broken {
            std::process::exit(3);
        }
        let say = |what: &str| {
            let mut log = std::fs::OpenOptions::new()
                .append(true)
                .create(true)
                .open(std::env::var_os(LOG).unwrap())
                .unwrap();
            writeln!(log, "{version} {what}").unwrap();
        };
        let [_, feed, automatic, newest_run] = &arguments[..] else {
            panic!("{arguments:?}");
        };
        let click = automatic == "click";
        let file = settings_file(Path::new(&std::env::var_os(LOG).unwrap()));
        let mut settings = Settings::load(&file);
        settings.update_automatically = automatic != "off";
        settings.local_files_newest_run = Some(policy::newest_run(version, Some(newest_run)));
        if let Some(receipt) = launch.receipt {
            receipt.acknowledge().unwrap();
            say("started after the update");
        } else if launch.error.is_some() {
            return say("is back");
        }
        // The app's own client. Making it prepares TLS for the one below.
        updates::updater(&spotifast::settings::ProxyConfig::Off).unwrap();
        let transport = ReqwestTransport::new(
            reqwest::blocking::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(60)),
        )
        .unwrap();
        let updater = Updater::new(config, transport).with_source(Source::local(feed).unwrap());
        if updates::install_kept_with(&updater, &mut settings, &file, arguments.clone()) {
            return say("quit to update");
        }
        let Some(release) = updater.check().unwrap() else {
            return say("is the newest");
        };
        if let Err(notice) = updates::support(&updater, &release) {
            assert!(notice.route.is_none());
            // Not only the button is missing: the download refuses as well.
            assert!(updates::download(&updater, &release, |_, _| {}).is_err());
            return say(&format!("only announces {}", release.version));
        }
        let offer = updates::offer(version, &release.version, &settings);
        if offer != Offer::Automatic && !click {
            return say(&format!("asks about {}", release.version));
        }
        match updates::download(&updater, &release, |_, _| {}) {
            Ok(prepared) => say(&format!("downloaded {}", prepared.version())),
            Err(_) => say(&format!("refused {}", release.version)),
        }
    }

    fn settings_file(log: &Path) -> PathBuf {
        log.with_extension("json")
    }

    /// The key every release here is signed with, and one that isn't it.
    fn key(seed: u8) -> Ed25519KeyPair {
        Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap()
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    impl Copy {
        fn portable(version: &str) -> Self {
            Self {
                version: version.into(),
                key: hex(key(7).public_key().as_ref()),
                name: updates::CONFIG.app_name.into(),
                broken: false,
            }
        }
    }

    /// A release's files, as the release workflow makes them, on a web server
    /// of their own.
    struct Feed {
        address: String,
        files: Arc<Mutex<HashMap<String, Vec<u8>>>>,
        asked: Arc<Mutex<Vec<String>>>,
    }

    impl Feed {
        /// `package` is the download of `version`, ending in `extension`.
        fn new(version: &str, extension: &str, package: Vec<u8>) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let feed = Self {
                address: format!("http://{}", listener.local_addr().unwrap()),
                files: Arc::default(),
                asked: Arc::default(),
            };
            let name = format!("{}.{extension}", stem(version));
            let checksums = format!("{}  {name}\n", hex(&Sha256::digest(&package)));
            let signature = key(7).sign(checksums.as_bytes()).as_ref().to_vec();
            {
                let mut files = feed.files.lock().unwrap();
                files.insert(name, package);
                files.insert("checksums.txt".into(), checksums.into_bytes());
                files.insert("checksums.txt.sig".into(), signature);
            }
            let (files, asked) = (feed.files.clone(), feed.asked.clone());
            let (address, version) = (feed.address.clone(), version.to_owned());
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let (files, asked) = (files.clone(), asked.clone());
                    let (address, version) = (address.clone(), version.clone());
                    std::thread::spawn(move || {
                        // A copy that hangs up early is not this side's problem.
                        let _ = answer(stream, &files, &asked, &address, &version);
                    });
                }
            });
            feed
        }

        fn change(&self, name: &str, change: impl FnOnce(&mut Vec<u8>)) {
            change(self.files.lock().unwrap().get_mut(name).unwrap());
        }

        fn remove(&self, name: &str) {
            self.files.lock().unwrap().remove(name).unwrap();
        }

        /// Whether the download itself was asked for since the last time.
        fn package_was_asked_for(&self) -> bool {
            std::mem::take(&mut *self.asked.lock().unwrap())
                .iter()
                .any(|name| name.starts_with("spotifast-"))
        }
    }

    fn stem(version: &str) -> String {
        format!("spotifast-local-files-v{version}-x86_64-pc-windows-msvc")
    }

    fn answer(
        mut stream: TcpStream,
        files: &Mutex<HashMap<String, Vec<u8>>>,
        asked: &Mutex<Vec<String>>,
        address: &str,
        version: &str,
    ) -> std::io::Result<()> {
        let mut request = BufReader::new(stream.try_clone()?).lines();
        let first = request.next().transpose()?.unwrap_or_default();
        while request
            .next()
            .transpose()?
            .is_some_and(|line| !line.is_empty())
        {}
        let name = first.split(' ').nth(1).unwrap_or_default();
        let name = name.trim_start_matches('/').to_owned();
        asked.lock().unwrap().push(name.clone());
        let body = if name == "latest.json" {
            let assets: Vec<_> = files
                .lock()
                .unwrap()
                .iter()
                .map(|(name, file)| {
                    serde_json::json!({
                        "name": name,
                        "browser_download_url": format!("{address}/{name}"),
                        "size": file.len(),
                    })
                })
                .collect();
            let release = serde_json::json!({
                "tag_name": format!("v{version}"),
                "html_url": format!("{address}/v{version}"),
                "assets": assets,
            });
            Some(release.to_string().into_bytes())
        } else {
            files.lock().unwrap().get(&name).cloned()
        };
        let status = if body.is_some() {
            "200 OK"
        } else {
            "404 Not Found"
        };
        let body = body.unwrap_or_default();
        write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )?;
        stream.write_all(&body)
    }

    /// A copy on this computer, and what its runs said.
    struct Installed {
        program: PathBuf,
        log: PathBuf,
    }

    impl Installed {
        fn new(program: &Path) -> Self {
            let log = std::env::temp_dir().join(format!("{}.log", unique()));
            Self {
                program: program.to_path_buf(),
                log,
            }
        }

        /// A portable copy in a folder of its own, with a file of the
        /// person's beside it.
        fn portable(copy: &Copy) -> Self {
            let folder = std::env::temp_dir().join(unique()).join("Spotifast Test");
            std::fs::create_dir_all(&folder).unwrap();
            let program = folder.join("spotifast.exe");
            std::fs::write(&program, copy.program()).unwrap();
            let marker = include_str!("../packaging/spotifast-portable.txt");
            std::fs::write(folder.join("spotifast-portable.txt"), marker).unwrap();
            std::fs::write(folder.join("mine.txt"), "mine").unwrap();
            Self::new(&program)
        }

        /// Runs it once and waits for what it starts to finish. What was
        /// said, by it and by what it started.
        fn run(&self, feed: &Feed, automatic: &str, newest_run: &str) -> Vec<String> {
            let _ = std::fs::remove_file(&self.log);
            let status = Command::new(&self.program)
                .args(["run", &feed.address, automatic, newest_run])
                .env(LOG, &self.log)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .status()
                .unwrap();
            assert!(status.success(), "{status}");
            let said = || {
                let text = std::fs::read_to_string(&self.log).unwrap_or_default();
                text.lines().map(str::to_owned).collect::<Vec<_>>()
            };
            let start = Instant::now();
            // The last thing said after a handoff is by the program the helper
            // started, and the helper's last act is its result.
            while said().last().is_some_and(|last| {
                last.ends_with("quit to update") || last.ends_with("after the update")
            }) || self.staged().iter().any(|folder| {
                folder.join("handoff.json").exists() && !folder.join("result.txt").exists()
            }) {
                assert!(
                    start.elapsed() < Duration::from_secs(120),
                    "{:?} {:?}",
                    said(),
                    self.helper_log()
                );
                std::thread::sleep(Duration::from_millis(50));
            }
            said()
        }

        fn forget(&self) {
            let _ = std::fs::remove_file(&self.log);
            let _ = std::fs::remove_file(settings_file(&self.log));
        }

        fn folder(&self) -> &Path {
            self.program.parent().unwrap()
        }

        /// The updater's folders beside the program.
        fn staged(&self) -> Vec<PathBuf> {
            std::fs::read_dir(self.folder())
                .unwrap()
                .flatten()
                .filter(|entry| entry.file_name().to_string_lossy().starts_with(STAGING))
                .map(|entry| entry.path())
                .collect()
        }

        fn helper_log(&self) -> Vec<String> {
            self.staged()
                .iter()
                .flat_map(|folder| ["helper.log", "result.txt"].map(|name| folder.join(name)))
                .filter_map(|file| std::fs::read_to_string(file).ok())
                .collect()
        }

        fn is(&self, copy: &Copy) -> bool {
            std::fs::read(&self.program).unwrap() == copy.program()
        }

        fn tried(&self) -> Option<String> {
            Settings::load(&settings_file(&self.log)).local_files_update_tried
        }

        fn discard(self) {
            self.forget();
            // The helper may still be closing.
            for _ in 0..100 {
                if std::fs::remove_dir_all(self.folder().parent().unwrap()).is_ok() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }

    fn unique() -> String {
        format!("spotifast-update-drill-{:016x}", rand::random::<u64>())
    }

    /// The portable ZIP of `copy`.
    fn archive(copy: &Copy) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        let name = format!("{}/spotifast.exe", stem(&copy.version));
        zip.start_file(name, options).unwrap();
        zip.write_all(&copy.program()).unwrap();
        zip.finish().unwrap().into_inner()
    }

    fn portable() {
        let old = Copy::portable(OLD);
        let new = Copy::portable(NEW);
        let package = archive(&new);
        let name = format!("{}.zip", stem(NEW));
        let feed = || Feed::new(NEW, "zip", package.clone());
        let announced = format!("{OLD} only announces {NEW}");
        let asks = format!("{OLD} asks about {NEW}");
        let downloaded = format!("{OLD} downloaded {NEW}");
        let updated = [
            format!("{OLD} quit to update"),
            format!("{NEW} started after the update"),
            format!("{NEW} is the newest"),
        ];
        let step = |what: &str| println!("update drill: {what}");

        step("a download in one run is installed at the next start");
        let (copy, server) = (Installed::portable(&old), feed());
        assert_eq!(copy.run(&server, "on", OLD), [downloaded.as_str()]);
        assert!(copy.is(&old), "nothing changes while it runs");
        assert_eq!(copy.run(&server, "on", OLD), updated);
        assert!(copy.is(&new));
        assert_eq!(
            std::fs::read(copy.folder().join("mine.txt")).unwrap(),
            b"mine"
        );
        assert_eq!(copy.helper_log().last().unwrap(), "Updated to 1.0.1");
        assert_eq!(
            copy.run(&server, "on", NEW),
            [format!("{NEW} is the newest")]
        );
        copy.discard();

        step("what the key did not sign is announced and never fetched");
        type Change = fn(&Feed);
        let changes: [(&str, Change); 4] = [
            ("changed checksums", |feed| {
                feed.change("checksums.txt", |text| text[0] ^= 1);
            }),
            ("no signature", |feed| feed.remove("checksums.txt.sig")),
            ("another key", |feed| {
                let text = feed.files.lock().unwrap()["checksums.txt"].clone();
                let signature = key(8).sign(&text).as_ref().to_vec();
                feed.change("checksums.txt.sig", |bytes| *bytes = signature);
            }),
            ("no checksums", |feed| feed.remove("checksums.txt")),
        ];
        let copy = Installed::portable(&old);
        for (why, change) in changes {
            let server = feed();
            change(&server);
            for _ in 0..2 {
                assert_eq!(copy.run(&server, "on", OLD), [announced.as_str()], "{why}");
            }
            assert!(!server.package_was_asked_for(), "{why}");
            assert!(copy.staged().is_empty(), "{why}");
            assert!(copy.is(&old), "{why}");
        }

        step("a copy that trusts another key takes nothing from us either");
        let stranger = Copy {
            key: hex(key(8).public_key().as_ref()),
            ..old.clone()
        };
        let other = Installed::portable(&stranger);
        assert_eq!(other.run(&feed(), "on", OLD), [announced.as_str()]);
        assert!(other.is(&stranger) && other.staged().is_empty());
        other.discard();

        step("a package that is not the signed one is refused");
        let server = feed();
        server.change(&name, |bytes| *bytes.last_mut().unwrap() ^= 1);
        assert_eq!(
            copy.run(&server, "on", OLD),
            [format!("{OLD} refused {NEW}")]
        );
        assert!(copy.staged().is_empty() && copy.is(&old));

        step("turned off, or gone back, nothing happens by itself");
        let server = feed();
        assert_eq!(copy.run(&server, "off", OLD), [asks.as_str()]);
        assert_eq!(copy.run(&server, "on", NEW), [asks.as_str()]);
        assert!(!server.package_was_asked_for() && copy.staged().is_empty());
        // Nor is a download from before either.
        assert_eq!(copy.run(&server, "on", OLD), [downloaded.as_str()]);
        assert_eq!(copy.run(&server, "off", OLD), [asks.as_str()]);
        assert_eq!(copy.run(&server, "on", NEW), [asks.as_str()]);
        assert!(copy.is(&old));

        step("a download changed on disk is not installed");
        let [staging] = &copy.staged()[..] else {
            panic!("one download is kept")
        };
        let kept = staging.join("spotifast.exe");
        let mut bytes = std::fs::read(&kept).unwrap();
        bytes.push(0);
        std::fs::write(&kept, bytes).unwrap();
        // It is downloaded again instead.
        assert_eq!(copy.run(&server, "on", OLD), [downloaded.as_str()]);
        let [staging] = &copy.staged()[..] else {
            panic!("only the new download is kept")
        };
        let signature = key(8).sign(&std::fs::read(staging.join("checksums.txt")).unwrap());
        std::fs::write(staging.join("checksums.txt.sig"), signature.as_ref()).unwrap();
        assert_eq!(copy.run(&server, "on", OLD), [downloaded.as_str()]);
        assert!(copy.is(&old));
        copy.discard();

        step("a version that does not start gives way to the old one");
        let broken = archive(&Copy {
            broken: true,
            ..new.clone()
        });
        let (copy, server) = (Installed::portable(&old), Feed::new(NEW, "zip", broken));
        assert_eq!(copy.run(&server, "on", OLD), [downloaded.as_str()]);
        assert_eq!(
            copy.run(&server, "on", OLD),
            [format!("{OLD} quit to update"), format!("{OLD} is back")]
        );
        assert!(copy.is(&old), "{:?}", copy.helper_log());
        assert_eq!(copy.tried().as_deref(), Some(NEW));

        step("the version that failed waits to be asked for");
        server.package_was_asked_for();
        for _ in 0..3 {
            assert_eq!(copy.run(&server, "on", OLD), [asks.as_str()]);
        }
        assert!(!server.package_was_asked_for());
        // A click still gets it, and it still doesn't install by itself.
        assert_eq!(copy.run(&server, "click", OLD), [downloaded.as_str()]);
        assert_eq!(copy.run(&server, "on", OLD), [asks.as_str()]);
        assert!(copy.is(&old));

        step("a later version installs by itself again");
        let later = Copy::portable(LATER);
        let server = Feed::new(LATER, "zip", archive(&later));
        assert_eq!(
            copy.run(&server, "on", OLD),
            [format!("{OLD} downloaded {LATER}")]
        );
        assert_eq!(
            copy.run(&server, "on", OLD),
            [
                format!("{OLD} quit to update"),
                format!("{LATER} started after the update"),
                format!("{LATER} is the newest"),
            ]
        );
        assert!(copy.is(&later));
        copy.discard();

        step("a copy of any other kind is only told");
        let copy = Installed::portable(&old);
        let marker = copy.folder().join("spotifast-portable.txt");
        std::fs::remove_file(&marker).unwrap();
        assert_eq!(copy.run(&feed(), "on", OLD), [announced.as_str()]);
        // Upstream's package leaves the same marker, in a folder the mod's
        // package did not record.
        let server = Feed::new(NEW, "msi", package);
        let marker = copy.folder().join("spotifast-installer.txt");
        let text = include_str!("../packaging/windows/spotifast-installer.txt");
        std::fs::write(marker, text).unwrap();
        assert_eq!(copy.run(&server, "on", OLD), [announced.as_str()]);
        assert!(!server.package_was_asked_for() && copy.staged().is_empty());
        assert!(copy.is(&old));
        copy.discard();
        step("done");
    }

    /// Updates the copy `packaging/windows/test-msi.py` installed at
    /// `program` with `package`: `updated`, or `restored` when the new
    /// version can't be installed or does not start.
    fn installed(program: &Path, package: &Path, expected: &str) {
        let copy = Installed::new(program);
        let server = Feed::new(NEW, "msi", std::fs::read(package).unwrap());
        assert_eq!(
            copy.run(&server, "on", OLD),
            [format!("{OLD} downloaded {NEW}")]
        );
        let said = copy.run(&server, "on", OLD);
        let wanted = match expected {
            "updated" => vec![
                format!("{OLD} quit to update"),
                format!("{NEW} started after the update"),
                format!("{NEW} is the newest"),
            ],
            "restored" => vec![format!("{OLD} quit to update"), format!("{OLD} is back")],
            other => panic!("{other}"),
        };
        assert_eq!(said, wanted, "{:?}", copy.helper_log());
        assert_eq!(copy.tried().as_deref(), Some(NEW));
        if expected == "restored" {
            for _ in 0..2 {
                let asks = [format!("{OLD} asks about {NEW}")];
                assert_eq!(copy.run(&server, "on", OLD), asks);
            }
        }
        copy.forget();
    }
}
