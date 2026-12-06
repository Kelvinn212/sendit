use std::{net::IpAddr, sync::Arc, time::Duration};

use anyhow::{anyhow, Result};
use axum_server::tls_rustls::RustlsConfig;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use rand::{rngs::OsRng, RngCore};
use rustls::{
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{verify_tls12_signature, verify_tls13_signature},
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime},
    DigitallySignedStruct, SignatureScheme,
};
use sha2::{Digest, Sha256};

#[allow(deprecated)]
fn default_provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

pub fn secret() -> String {
    let mut bytes = [0; 32];
    OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

pub fn equal(left: &str, right: &str) -> bool {
    use subtle::ConstantTimeEq;
    bool::from(Sha256::digest(left).ct_eq(&Sha256::digest(right)))
}

pub fn sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

pub fn sign<T: serde::Serialize>(key: &SigningKey, value: &T) -> Result<String> {
    Ok(hex::encode(
        key.sign(&serde_json::to_vec(value)?).to_bytes(),
    ))
}

pub fn verify<T: serde::Serialize>(id: &str, value: &T, signature: &str) -> Result<()> {
    let bytes: [u8; 32] = hex::decode(id)?
        .try_into()
        .map_err(|_| anyhow!("Invalid device key"))?;
    let key = VerifyingKey::from_bytes(&bytes)?;
    let signature = Signature::from_slice(&hex::decode(signature)?)?;
    key.verify_strict(&serde_json::to_vec(value)?, &signature)?;
    Ok(())
}

pub async fn tls(ips: Vec<IpAddr>) -> Result<(RustlsConfig, String)> {
    let names: Vec<_> = std::iter::once("sendit.local".into())
        .chain(ips.iter().map(ToString::to_string))
        .collect();
    let cert = rcgen::generate_simple_self_signed(names)?;
    let fingerprint = sha256(cert.cert.der());
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()));
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(default_provider()))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(vec![cert.cert.der().clone()], key)?;
    Ok((RustlsConfig::from_config(Arc::new(config)), fingerprint))
}

pub fn client(fingerprint: Option<String>) -> Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .read_timeout(Duration::from_secs(35));
    if let Some(fingerprint) = fingerprint {
        let config = rustls::ClientConfig::builder_with_provider(Arc::new(default_provider()))
            .with_safe_default_protocol_versions()?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(PinnedCertificate(fingerprint)))
            .with_no_client_auth();
        builder = builder.use_preconfigured_tls(config);
    }
    Ok(builder.build()?)
}

#[derive(Debug)]
struct PinnedCertificate(String);

impl ServerCertVerifier for PinnedCertificate {
    fn verify_server_cert(
        &self,
        cert: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if equal(&sha256(cert), &self.0) {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General(
                "Sendit certificate fingerprint changed".into(),
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            message,
            cert,
            signature,
            &default_provider().signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            cert,
            signature,
            &default_provider().signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}
