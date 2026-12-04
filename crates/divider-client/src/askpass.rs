//! Password, 2FA and host-key prompts from `ssh`, shown by the app.
//!
//! `ssh` runs `SSH_ASKPASS` (this binary) with the prompt as argument; with
//! `DIVIDER_ASKPASS` set the binary acts as the helper and asks the client
//! over loopback TCP, authenticated by a random token passed in the
//! environment. Works the same with Win32-OpenSSH (`SSH_ASKPASS_REQUIRE=force`).

use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{JoinHandle, JoinSet};

use divider_proto::rpc::SignInKind;

use crate::{Prompt, PromptKind, Prompter};

pub(crate) const ADDR_ENV: &str = "DIVIDER_ASKPASS";
pub(crate) const TOKEN_ENV: &str = "DIVIDER_ASKPASS_TOKEN";
const MAX_REQUEST: u64 = 64 * 1024;
/// The helper sends its request at once; a connection silent for longer is
/// dropped.
const READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Passwords and passphrases by prompt text, for the client's lifetime.
pub(crate) type Cache = Arc<Mutex<HashMap<String, String>>>;

/// What one attempt's prompts did (spec 011 research R4).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Record {
    /// A prompt the policy did not allow (the attempt fails as sign-in needed).
    pub refused: Option<SignInKind>,
    /// The last password or code prompt shown to the owner.
    pub asked: Option<SignInKind>,
}

/// The prompt server for one connection attempt.
pub(crate) struct Askpass {
    pub addr: SocketAddr,
    pub token: String,
    pub record: Arc<Mutex<Record>>,
    task: JoinHandle<()>,
}

impl Drop for Askpass {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Askpass {
    /// `ask`: prompts may reach the owner; else only a remembered password
    /// is given (once per attempt) and every other prompt is refused.
    pub async fn start(prompter: Prompter, cache: Cache, ask: bool) -> std::io::Result<Askpass> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let addr = listener.local_addr()?;
        let mut raw = [0u8; 32];
        getrandom::getrandom(&mut raw).map_err(|e| std::io::Error::other(e.to_string()))?;
        let token: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        let expected = token.clone();
        let record = Arc::new(Mutex::new(Record::default()));
        let rec = record.clone();
        let task = tokio::spawn(async move {
            // Prompts this attempt has already answered from the cache.
            let used = Arc::new(Mutex::new(HashSet::new()));
            // Each connection on its own: a local process that connects and
            // stalls cannot hold up ssh's prompt. Aborting this task (drop)
            // aborts them all with the set.
            let mut connections = JoinSet::new();
            while let Ok((stream, _)) = listener.accept().await {
                let ctx = Ctx {
                    prompter: prompter.clone(),
                    cache: cache.clone(),
                    used: used.clone(),
                    record: rec.clone(),
                    ask,
                };
                connections.spawn(serve(stream, ctx, expected.clone()));
                while connections.try_join_next().is_some() {}
            }
        });
        Ok(Askpass {
            addr,
            token,
            record,
            task,
        })
    }
}

/// What a prompt connection answers with.
struct Ctx {
    prompter: Prompter,
    cache: Cache,
    /// Prompts this attempt has already answered from the cache.
    used: Arc<Mutex<HashSet<String>>>,
    record: Arc<Mutex<Record>>,
    ask: bool,
}

async fn serve(mut stream: TcpStream, ctx: Ctx, expected: String) {
    let mut request = Vec::new();
    let mut limited = (&mut stream).take(MAX_REQUEST);
    let read = tokio::time::timeout(READ_TIMEOUT, limited.read_to_end(&mut request)).await;
    if !matches!(read, Ok(Ok(_))) {
        return;
    }
    let reply = match parse_request(&request, &expected) {
        Some((hint, text)) => answer(&ctx, &hint, text).await,
        None => None,
    };
    let body = match reply {
        Some(a) => format!("OK\n{a}"),
        None => "CANCEL\n".to_owned(),
    };
    let _ = stream.write_all(body.as_bytes()).await;
}

/// `<token>\n<SSH_ASKPASS_PROMPT>\n<prompt>` → (hint, prompt), if the token matches.
fn parse_request(request: &[u8], token: &str) -> Option<(String, String)> {
    let text = String::from_utf8_lossy(request);
    let mut parts = text.splitn(3, '\n');
    let got = parts.next()?;
    // Constant-time comparison: the token is the only secret here.
    if got.len() != token.len()
        || got
            .bytes()
            .zip(token.bytes())
            .fold(0, |acc, (a, b)| acc | (a ^ b))
            != 0
    {
        return None;
    }
    Some((
        parts.next()?.to_owned(),
        parts.next().unwrap_or("").to_owned(),
    ))
}

pub(crate) fn classify(hint: &str, text: &str) -> PromptKind {
    let t = text.to_lowercase();
    if hint == "confirm" || t.contains("authenticity of host") || t.contains("continue connecting")
    {
        PromptKind::HostKey
    } else if t.contains("password") || t.contains("passphrase") {
        PromptKind::Password
    } else {
        PromptKind::Code
    }
}

fn sign_in_kind(kind: PromptKind) -> SignInKind {
    match kind {
        PromptKind::Password => SignInKind::Password,
        PromptKind::HostKey => SignInKind::HostKey,
        PromptKind::Code | PromptKind::EnableLinger => SignInKind::Code,
    }
}

async fn answer(ctx: &Ctx, hint: &str, text: String) -> Option<String> {
    let Ctx {
        prompter,
        cache,
        used,
        record,
        ask,
    } = ctx;
    let kind = classify(hint, &text);
    if kind == PromptKind::Password {
        let cached = cache.lock().expect("cache").get(&text).cloned();
        match cached {
            // First time this attempt: reuse the remembered answer.
            Some(a) if used.lock().expect("used").insert(text.clone()) => return Some(a),
            // Asked again in the same attempt: ssh rejected it.
            Some(_) => {
                cache.lock().expect("cache").remove(&text);
            }
            None => {}
        }
    }
    if !ask {
        record.lock().expect("record").refused = Some(sign_in_kind(kind));
        return None;
    }
    if matches!(kind, PromptKind::Password | PromptKind::Code) {
        record.lock().expect("record").asked = Some(sign_in_kind(kind));
    }
    let reply = prompter(Prompt {
        kind,
        text: text.clone(),
    })
    .await?;
    if kind == PromptKind::Password {
        used.lock().expect("used").insert(text.clone());
        cache.lock().expect("cache").insert(text, reply.clone());
    }
    Some(reply)
}

/// Call first in `main` of any binary that connects: when `ssh` started
/// this process as its askpass helper, answers the prompt and returns the
/// exit code; otherwise returns `None`.
pub fn askpass_main() -> Option<i32> {
    let addr = std::env::var(ADDR_ENV).ok()?;
    let token = std::env::var(TOKEN_ENV).unwrap_or_default();
    let hint = std::env::var("SSH_ASKPASS_PROMPT").unwrap_or_default();
    let prompt = std::env::args().skip(1).collect::<Vec<_>>().join(" ");
    Some(match helper(&addr, &token, &hint, &prompt) {
        // The inherited std handle (ssh's pipe), no console needed, so a
        // GUI-subsystem binary works as the helper too.
        Ok(Some(answer)) if writeln!(std::io::stdout(), "{answer}").is_ok() => 0,
        _ => 1,
    })
}

fn helper(addr: &str, token: &str, hint: &str, prompt: &str) -> std::io::Result<Option<String>> {
    let mut stream = std::net::TcpStream::connect(addr)?;
    stream.write_all(format!("{token}\n{hint}\n{prompt}").as_bytes())?;
    stream.shutdown(std::net::Shutdown::Write)?;
    let mut reply = String::new();
    stream.take(MAX_REQUEST).read_to_string(&mut reply)?;
    Ok(reply.strip_prefix("OK\n").map(str::to_owned))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn classifies_ssh_prompts() {
        let host = "The authenticity of host 'h (1.2.3.4)' can't be established.\nED25519 key fingerprint is SHA256:x.\nAre you sure you want to continue connecting (yes/no/[fingerprint])?";
        assert_eq!(classify("", host), PromptKind::HostKey);
        assert_eq!(classify("", "u@h's password: "), PromptKind::Password);
        assert_eq!(
            classify("", "Enter passphrase for key '/k': "),
            PromptKind::Password
        );
        assert_eq!(classify("", "Verification code: "), PromptKind::Code);
        assert_eq!(
            classify("confirm", "Allow use of key?"),
            PromptKind::HostKey
        );
    }

    #[test]
    fn rejects_wrong_token() {
        assert_eq!(
            parse_request(b"abcd\n\nPassword:", "abcd"),
            Some((String::new(), "Password:".into()))
        );
        assert_eq!(parse_request(b"abce\n\nPassword:", "abcd"), None);
        assert_eq!(parse_request(b"abc\n\nPassword:", "abcd"), None);
        assert_eq!(parse_request(b"", "abcd"), None);
    }

    fn counting_prompter(answer: &'static str, asked: Arc<AtomicUsize>) -> Prompter {
        Arc::new(move |_p: Prompt| {
            asked.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move { Some(answer.to_owned()) })
        })
    }

    async fn ask(askpass: &Askpass, prompt: &str) -> Option<String> {
        let (addr, token, prompt) = (
            askpass.addr.to_string(),
            askpass.token.clone(),
            prompt.to_owned(),
        );
        tokio::task::spawn_blocking(move || helper(&addr, &token, "", &prompt).unwrap())
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn password_is_cached_per_client_and_dropped_when_rejected() {
        let asked = Arc::new(AtomicUsize::new(0));
        let cache = Cache::default();
        let p = counting_prompter("hunter2", asked.clone());
        let first = Askpass::start(p.clone(), cache.clone(), true)
            .await
            .unwrap();
        assert_eq!(
            ask(&first, "u@h's password: ").await.as_deref(),
            Some("hunter2")
        );
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        drop(first);
        // A reconnect (new attempt) reuses the cached password silently.
        let second = Askpass::start(p.clone(), cache.clone(), true)
            .await
            .unwrap();
        assert_eq!(
            ask(&second, "u@h's password: ").await.as_deref(),
            Some("hunter2")
        );
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        // ssh asking again in the same attempt means it was wrong: ask the user.
        assert_eq!(
            ask(&second, "u@h's password: ").await.as_deref(),
            Some("hunter2")
        );
        assert_eq!(asked.load(Ordering::SeqCst), 2);
        // Codes are never cached.
        ask(&second, "Verification code: ").await;
        ask(&second, "Verification code: ").await;
        assert_eq!(asked.load(Ordering::SeqCst), 4);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_stalled_local_connection_does_not_block_prompts() {
        let asked = Arc::new(AtomicUsize::new(0));
        let a = Askpass::start(
            counting_prompter("pw", asked.clone()),
            Cache::default(),
            true,
        )
        .await
        .unwrap();
        // Connects and never sends anything (or never closes its side).
        let _stuck = tokio::net::TcpStream::connect(a.addr).await.unwrap();
        let answer = tokio::time::timeout(std::time::Duration::from_secs(3), ask(&a, "Password:"))
            .await
            .expect("answered while another connection is stuck");
        assert_eq!(answer.as_deref(), Some("pw"));
    }

    #[tokio::test]
    async fn cancel_and_bad_token() {
        let p: Prompter = Arc::new(|_p: Prompt| Box::pin(async { None }));
        let a = Askpass::start(p, Cache::default(), true).await.unwrap();
        assert_eq!(ask(&a, "Password:").await, None);
        let (addr, prompt) = (a.addr.to_string(), "Password:".to_owned());
        let r = tokio::task::spawn_blocking(move || helper(&addr, "wrong", "", &prompt).unwrap())
            .await
            .unwrap();
        assert_eq!(r, None);
    }

    #[tokio::test]
    async fn without_asking_only_a_remembered_password_is_given() {
        let asked = Arc::new(AtomicUsize::new(0));
        let cache = Cache::default();
        let p = counting_prompter("pw", asked.clone());
        // Nothing remembered: refused, recorded, the owner never asked.
        let a = Askpass::start(p.clone(), cache.clone(), false)
            .await
            .unwrap();
        assert_eq!(ask(&a, "u@h's password: ").await, None);
        assert_eq!(a.record.lock().unwrap().refused, Some(SignInKind::Password));
        drop(a);
        // Remembered from an owner action: given once per attempt.
        cache
            .lock()
            .unwrap()
            .insert("u@h's password: ".into(), "pw".into());
        let a = Askpass::start(p.clone(), cache.clone(), false)
            .await
            .unwrap();
        assert_eq!(ask(&a, "u@h's password: ").await.as_deref(), Some("pw"));
        assert_eq!(a.record.lock().unwrap().refused, None);
        // Rejected (asked again): refused, not asked.
        assert_eq!(ask(&a, "u@h's password: ").await, None);
        // Codes and host keys are never answered.
        assert_eq!(ask(&a, "Verification code: ").await, None);
        assert_eq!(a.record.lock().unwrap().refused, Some(SignInKind::Code));
        let host = "The authenticity of host 'h' can't be established.";
        assert_eq!(ask(&a, host).await, None);
        assert_eq!(a.record.lock().unwrap().refused, Some(SignInKind::HostKey));
        assert_eq!(asked.load(Ordering::SeqCst), 0);
    }
}
