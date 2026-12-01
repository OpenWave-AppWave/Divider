//! The daemon's in-memory certificate authority for inspected connections
//! (spec 010 research R8): ECDSA P-256, valid 10 years, key in memory only
//! (carried across a handover); leaf certificates per host, 24 h, cached;
//! public files `ca-<fp>.pem` and `bundle-<fp>.pem` for the session's trust
//! variables.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose, PKCS_ECDSA_P256_SHA256, SanType,
};
use rustls::ServerConfig;
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;
use zeroize::Zeroizing;

/// Subject prefix of every Divider CA: such certificates never enter the
/// upstream trust store (FR-017).
pub const SUBJECT: &str = "Divider session proxy";
/// Leaves are minted again after this (they are valid 24 h).
const LEAF_REUSE: Duration = Duration::from_secs(23 * 3600);
/// Most cached leaves (a `*.domain` pattern lets a session ask for any
/// number of names).
const MAX_LEAVES: usize = 512;

/// The TLS implementation every vault connection uses (ring: no C/C++
/// toolchain for the static build).
pub fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

pub struct Ca {
    key_der: Zeroizing<Vec<u8>>,
    cert_der: Vec<u8>,
    issuer: Issuer<'static, KeyPair>,
    fingerprint: String,
    leaves: Mutex<HashMap<String, (Instant, Arc<ServerConfig>)>>,
}

fn ca_params(tag: &str) -> CertificateParams {
    let mut p = CertificateParams::default();
    p.distinguished_name
        .push(DnType::CommonName, format!("{SUBJECT} {tag}"));
    p.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    p.key_usages = vec![
        KeyUsagePurpose::KeyCertSign,
        KeyUsagePurpose::CrlSign,
        KeyUsagePurpose::DigitalSignature,
    ];
    p
}

fn err(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

impl Ca {
    /// A new CA; `tag` (the daemon's lineage) ends its subject, so the
    /// handover successor rebuilds the same issuer.
    pub fn generate(tag: &str) -> io::Result<Ca> {
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).map_err(err)?;
        let mut params = ca_params(tag);
        let now = OffsetDateTime::now_utc();
        params.not_before = now - time::Duration::hours(1);
        params.not_after = now + time::Duration::days(3653);
        let cert = params.self_signed(&key).map_err(err)?;
        let cert_der = cert.der().to_vec();
        let key_der = Zeroizing::new(key.serialize_der());
        Ok(Ca::assemble(
            key_der,
            cert_der,
            Issuer::new(ca_params(tag), key),
        ))
    }

    /// The CA handed over by the previous build.
    pub fn from_der(tag: &str, key_der: Vec<u8>, cert_der: Vec<u8>) -> io::Result<Ca> {
        let key_der = Zeroizing::new(key_der);
        let pkcs8 = PrivatePkcs8KeyDer::from(key_der.as_slice());
        let key =
            KeyPair::from_pkcs8_der_and_sign_algo(&pkcs8, &PKCS_ECDSA_P256_SHA256).map_err(err)?;
        if cert_der.first() != Some(&0x30) || !is_divider_ca(&cert_der) {
            return Err(err("not a Divider CA certificate"));
        }
        Ok(Ca::assemble(
            key_der,
            cert_der,
            Issuer::new(ca_params(tag), key),
        ))
    }

    fn assemble(
        key_der: Zeroizing<Vec<u8>>,
        cert_der: Vec<u8>,
        issuer: Issuer<'static, KeyPair>,
    ) -> Ca {
        let digest = Sha256::digest(&cert_der);
        let fingerprint: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
        Ca {
            key_der,
            cert_der,
            issuer,
            fingerprint,
            leaves: Mutex::new(HashMap::new()),
        }
    }

    pub fn key_der(&self) -> &[u8] {
        &self.key_der
    }

    pub fn cert_der(&self) -> &[u8] {
        &self.cert_der
    }

    /// First 16 hex digits of the certificate's SHA-256.
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// TLS settings presenting a leaf for `host` (a DNS name or an IP
    /// literal, IPv6 without brackets), ALPN `http/1.1` only.
    pub fn server_config(&self, host: &str) -> io::Result<Arc<ServerConfig>> {
        let mut leaves = self.leaves.lock().expect("leaves");
        if let Some((made, config)) = leaves.get(host)
            && made.elapsed() < LEAF_REUSE
        {
            return Ok(config.clone());
        }
        let (cert, key) = self.mint(host)?;
        let mut config = ServerConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .map_err(err)?
            .with_no_client_auth()
            .with_single_cert(vec![cert], key)
            .map_err(err)?;
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        let config = Arc::new(config);
        if leaves.len() >= MAX_LEAVES {
            leaves.retain(|_, (made, _)| made.elapsed() < LEAF_REUSE);
            if leaves.len() >= MAX_LEAVES {
                leaves.clear();
            }
        }
        leaves.insert(host.to_owned(), (Instant::now(), config.clone()));
        Ok(config)
    }

    /// A leaf certificate for `host` signed by this CA.
    pub fn mint(
        &self,
        host: &str,
    ) -> io::Result<(CertificateDer<'static>, PrivateKeyDer<'static>)> {
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).map_err(err)?;
        let mut params = CertificateParams::default();
        params.distinguished_name.push(DnType::CommonName, host);
        params.subject_alt_names = vec![match host.parse::<std::net::IpAddr>() {
            Ok(ip) => SanType::IpAddress(ip),
            Err(_) => SanType::DnsName(host.try_into().map_err(err)?),
        }];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.use_authority_key_identifier_extension = true;
        let now = OffsetDateTime::now_utc();
        params.not_before = now - time::Duration::hours(1);
        params.not_after = now + time::Duration::hours(24);
        let cert = params.signed_by(&key, &self.issuer).map_err(err)?;
        let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));
        Ok((cert.der().clone(), key_der))
    }

    pub fn ca_file(&self, dir: &Path) -> PathBuf {
        dir.join(format!("ca-{}.pem", self.fingerprint))
    }

    pub fn bundle_file(&self, dir: &Path) -> PathBuf {
        dir.join(format!("bundle-{}.pem", self.fingerprint))
    }

    /// Writes the public files under `dir` (0700) when missing: the CA, and
    /// the host's trust roots plus the CA. Public data only.
    pub fn write_files(&self, dir: &Path) -> io::Result<()> {
        let mut b = std::fs::DirBuilder::new();
        b.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
        b.create(dir)?;
        let ca_pem = pem(&self.cert_der);
        let ca = self.ca_file(dir);
        if !ca.exists() {
            write_public(&ca, ca_pem.as_bytes())?;
        }
        let bundle = self.bundle_file(dir);
        if !bundle.exists() {
            let mut text = String::new();
            for root in host_roots() {
                text.push_str(&pem(&root));
            }
            text.push_str(&ca_pem);
            write_public(&bundle, text.as_bytes())?;
        }
        Ok(())
    }
}

/// Atomically writes a world-readable public file.
fn write_public(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    std::fs::write(&tmp, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o644))?;
    }
    std::fs::rename(&tmp, path)
}

/// PEM text of a DER certificate.
pub fn pem(der: &[u8]) -> String {
    let b64 = base64::engine::general_purpose::STANDARD.encode(der);
    let mut out = String::from("-----BEGIN CERTIFICATE-----\n");
    for line in b64.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(line).expect("base64 is ASCII"));
        out.push('\n');
    }
    out.push_str("-----END CERTIFICATE-----\n");
    out
}

/// The host's trust roots, without any Divider CA (a daemon started from a
/// session with hidden keys sees a bundle holding one).
pub fn host_roots() -> Vec<CertificateDer<'static>> {
    let found = rustls_native_certs::load_native_certs();
    if found.certs.is_empty() && !found.errors.is_empty() {
        crate::log!("host trust roots: {} errors", found.errors.len());
    }
    found
        .certs
        .into_iter()
        .filter(|c| !is_divider_ca(c))
        .collect()
}

/// Whether `cert` is a Divider CA (its subject starts with [`SUBJECT`]).
pub fn is_divider_ca(cert: &[u8]) -> bool {
    cert.windows(SUBJECT.len()).any(|w| w == SUBJECT.as_bytes())
}
