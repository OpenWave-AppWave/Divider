//! Sessions with keys (spec 010 T024, T030, T032): real PTYs started by the
//! daemon's `session.create`, their environment read back from a file.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use divider_proto::rpc::{
    CreateOptions, CreateParams, Grant, GrantMode, KeySource, Secret, SessionInfo, SessionRef, code,
};

use crate::paths::Paths;
use crate::server::Daemon;

const VALUE: &str = "sk-test-SESSIONVALUEAAAAAAAAAAAAAAAAAAAAA";
const ENV_VALUE: &str = "postgres://u:SESSIONENVVALUE@db/x";

struct Setup {
    daemon: Arc<Daemon>,
    dir: PathBuf,
    project: String,
}

fn setup(name: &str) -> Setup {
    let dir = crate::daemon::tests::test_dir(&format!("sv-{name}"));
    let project = dir.join("shop");
    std::fs::create_dir_all(project.join(".git")).unwrap();
    let paths = Paths::new(&dir.join(".divider"), "0.0.1-0123456789abcdef");
    paths.create().unwrap();
    Setup {
        daemon: Daemon::new(paths, 0),
        project: project
            .canonicalize()
            .unwrap()
            .to_string_lossy()
            .into_owned(),
        dir,
    }
}

fn grant(item: &str, env: &str, mode: GrantMode, value: &str, project: &str) -> Grant {
    Grant {
        item: item.into(),
        version: 1,
        name: format!("Key {item}"),
        env: env.into(),
        mode,
        value: Secret::new(value.into()),
        project: project.into(),
        hosts: if mode == GrantMode::Hidden {
            vec!["api.test.example".into()]
        } else {
            Vec::new()
        },
        methods: None,
        header: None,
    }
}

impl Setup {
    /// Starts `env > <file>; sleep` in `cwd`; returns the session and file.
    fn start(
        &self,
        name: &str,
        cwd: &str,
        grants: Vec<Grant>,
        parent: Option<u64>,
        outlive: bool,
    ) -> Result<(SessionInfo, PathBuf), divider_proto::rpc::RpcError> {
        let out = self.dir.join(format!("{name}.env"));
        let mut opts = CreateOptions::default();
        opts.grants = grants;
        opts.parent = parent;
        opts.outlive = outlive;
        opts.hooks = false;
        let v = self.daemon.create(
            CreateParams {
                name: Some(name.into()),
                command: vec![
                    "sh".into(),
                    "-c".into(),
                    format!(
                        "env > {0}.tmp; mv {0}.tmp {0}; exec sleep 600",
                        out.display()
                    ),
                ],
                cwd: Some(cwd.into()),
                cols: 80,
                rows: 24,
            },
            opts,
        )?;
        Ok((serde_json::from_value(v).unwrap(), out))
    }

    fn kill(&self, name: &str) {
        let _ = self.daemon.kill(SessionRef {
            session: name.into(),
        });
    }
}

fn env_file(path: &Path) -> String {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(text) = std::fs::read_to_string(path) {
            return text;
        }
        assert!(Instant::now() < deadline, "no {}", path.display());
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn var(env: &str, name: &str) -> Option<String> {
    env.lines()
        .find_map(|l| l.strip_prefix(&format!("{name}=")))
        .map(str::to_owned)
}

#[tokio::test(flavor = "multi_thread")]
async fn hidden_keys_put_placeholders_and_proxy_variables_in_the_session() {
    let s = setup("hidden");
    let (info, out) = s
        .start(
            "a",
            &s.project,
            vec![grant(
                "a",
                "OPENAI_API_KEY",
                GrantMode::Hidden,
                VALUE,
                &s.project,
            )],
            None,
            false,
        )
        .unwrap();
    let env = env_file(&out);
    assert!(!env.contains(VALUE), "the value never reaches the session");
    let ph = var(&env, "OPENAI_API_KEY").unwrap();
    assert!(ph.starts_with("sk-test-") && ph.len() >= VALUE.len());
    let proxy = var(&env, "HTTPS_PROXY").unwrap();
    assert!(proxy.starts_with("http://127.0.0.1:"));
    assert_eq!(var(&env, "https_proxy").unwrap(), proxy);
    assert_eq!(var(&env, "NODE_USE_ENV_PROXY").as_deref(), Some("1"));
    assert_eq!(
        var(&env, "NO_PROXY").as_deref(),
        Some("localhost,127.0.0.1,::1")
    );
    let bundle = var(&env, "SSL_CERT_FILE").unwrap();
    assert!(bundle.contains("/run/vault/bundle-") && Path::new(&bundle).exists());
    assert!(
        var(&env, "NODE_EXTRA_CA_CERTS")
            .unwrap()
            .contains("/run/vault/ca-")
    );
    for v in [
        "CURL_CA_BUNDLE",
        "REQUESTS_CA_BUNDLE",
        "GIT_SSL_CAINFO",
        "CARGO_HTTP_CAINFO",
        "PIP_CERT",
        "AWS_CA_BUNDLE",
    ] {
        assert_eq!(var(&env, v).unwrap(), bundle, "{v}");
    }
    assert_eq!(info.keys.len(), 1);
    assert_eq!(info.keys[0].mode, GrantMode::Hidden);
    // A session without keys gets none of it.
    let (info, out) = s
        .start("plain", &s.project, Vec::new(), None, false)
        .unwrap();
    let env = env_file(&out);
    assert!(var(&env, "NODE_USE_ENV_PROXY").is_none());
    assert!(var(&env, "HTTPS_PROXY").is_none_or(|p| p != proxy));
    assert!(info.keys.is_empty());
    s.kill("a");
    s.kill("plain");
    assert!(!s.daemon.vault.has_live(), "grants end with the session");
}

#[tokio::test(flavor = "multi_thread")]
async fn invalid_grants_start_nothing_and_keep_nothing() {
    let s = setup("invalid");
    let before = s.daemon.sessions.lock().unwrap().len();
    let e = s
        .start(
            "x",
            &s.project,
            vec![grant(
                "a",
                "PATH",
                GrantMode::Hidden,
                "MARKERVALUE1",
                &s.project,
            )],
            None,
            false,
        )
        .unwrap_err();
    assert_eq!(e.code, code::KEY_REJECTED);
    assert!(!serde_json::to_string(&e).unwrap().contains("MARKERVALUE"));
    let other = s.dir.join("other");
    std::fs::create_dir_all(&other).unwrap();
    let other = other.canonicalize().unwrap().to_string_lossy().into_owned();
    let e = s
        .start(
            "x",
            &s.project,
            vec![grant("a", "K", GrantMode::Env, "v", &other)],
            None,
            false,
        )
        .unwrap_err();
    assert_eq!(e.code, code::KEY_PROJECT_MISMATCH);
    let e = s
        .start(
            "x",
            &s.project,
            vec![
                grant("a", "K", GrantMode::Env, "v", &s.project),
                grant("b", "K", GrantMode::Hidden, VALUE, &s.project),
            ],
            None,
            false,
        )
        .unwrap_err();
    assert_eq!(e.code, code::KEY_REJECTED);
    assert_eq!(
        s.daemon.sessions.lock().unwrap().len(),
        before,
        "no session"
    );
    assert!(!s.daemon.vault.has_live(), "no retained value");
}

#[tokio::test(flavor = "multi_thread")]
async fn env_mode_values_are_visible_and_revoke_reports_them_exposed() {
    let s = setup("envmode");
    let (info, out) = s
        .start(
            "e",
            &s.project,
            vec![grant(
                "e",
                "DATABASE_URL",
                GrantMode::Env,
                ENV_VALUE,
                &s.project,
            )],
            None,
            false,
        )
        .unwrap();
    let env = env_file(&out);
    assert_eq!(var(&env, "DATABASE_URL").as_deref(), Some(ENV_VALUE));
    assert!(
        var(&env, "NODE_USE_ENV_PROXY").is_none(),
        "no proxy without hidden keys"
    );
    assert_eq!(info.keys[0].mode, GrantMode::Env);
    let (r, _) = s.daemon.vault.revoke(Some(info.id), None).unwrap();
    assert_eq!(r.exposed, ["Key e"]);
    s.kill("e");
}

#[tokio::test(flavor = "multi_thread")]
async fn helpers_inherit_hidden_keys_of_the_same_project_only() {
    let s = setup("helpers");
    let (parent, out) = s
        .start(
            "agent",
            &s.project,
            vec![
                grant("a", "OPENAI_API_KEY", GrantMode::Hidden, VALUE, &s.project),
                grant("e", "DATABASE_URL", GrantMode::Env, ENV_VALUE, &s.project),
            ],
            None,
            false,
        )
        .unwrap();
    let penv = env_file(&out);
    let ph = var(&penv, "OPENAI_API_KEY").unwrap();
    // Same project (a subfolder): the placeholder, its own proxy; no env key.
    let sub = format!("{}/src", s.project);
    std::fs::create_dir_all(&sub).unwrap();
    let (helper, out) = s
        .start("helper", &sub, Vec::new(), Some(parent.id), true)
        .unwrap();
    let henv = env_file(&out);
    assert_eq!(var(&henv, "OPENAI_API_KEY").as_deref(), Some(ph.as_str()));
    assert!(
        var(&henv, "DATABASE_URL").is_none(),
        "env keys are never inherited"
    );
    let hproxy = var(&henv, "HTTPS_PROXY").unwrap();
    assert_ne!(hproxy, var(&penv, "HTTPS_PROXY").unwrap(), "own listener");
    assert_eq!(helper.keys[0].source, KeySource::Inherited);
    // The helper's proxy answers (405 for a plain request).
    let port: u16 = hproxy.rsplit(':').next().unwrap().parse().unwrap();
    let mut c = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    c.write_all(b"GET / HTTP/1.1\r\n\r\n").await.unwrap();
    let mut text = String::new();
    c.read_to_string(&mut text).await.unwrap();
    assert!(text.starts_with("HTTP/1.1 405"), "{text}");
    // Another project: nothing.
    let other = s.dir.join("other");
    std::fs::create_dir_all(&other).unwrap();
    let (stranger, out) = s
        .start(
            "stranger",
            other.to_str().unwrap(),
            Vec::new(),
            Some(parent.id),
            true,
        )
        .unwrap();
    let senv = env_file(&out);
    assert!(var(&senv, "OPENAI_API_KEY").is_none());
    assert!(stranger.keys.is_empty());
    // The outliving helper keeps the grant after the parent ends.
    s.kill("agent");
    let rows = s.daemon.vault.rows(None);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].session, helper.id);
    s.kill("helper");
    s.kill("stranger");
    assert!(!s.daemon.vault.has_live());
}

#[tokio::test(flavor = "multi_thread")]
async fn revoking_on_the_parent_reaches_the_helper() {
    let s = setup("cascade");
    let (parent, _) = s
        .start(
            "agent",
            &s.project,
            vec![grant(
                "a",
                "OPENAI_API_KEY",
                GrantMode::Hidden,
                VALUE,
                &s.project,
            )],
            None,
            false,
        )
        .unwrap();
    let (helper, _) = s
        .start("helper", &s.project, Vec::new(), Some(parent.id), false)
        .unwrap();
    let (r, touched) = s.daemon.vault.revoke(Some(parent.id), Some("a")).unwrap();
    assert_eq!(r.revoked.len(), 2);
    assert_eq!(touched, [parent.id, helper.id]);
    assert!(s.daemon.vault.hidden_for(helper.id).is_empty());
    s.kill("agent");
}
