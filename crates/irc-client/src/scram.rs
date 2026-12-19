//! SASL SCRAM-SHA-256 (RFC 5802, RFC 7677): logs in without sending the
//! password, and checks that the server knows it too.

use std::num::NonZeroU32;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use ring::rand::SecureRandom;
use ring::{digest, hmac, pbkdf2};

/// Refuse absurd iteration counts from a hostile server (they'd hang us).
const MAX_ITERATIONS: u32 = 1_000_000;
/// Base64 of the GS2 header "n,," (no channel binding, no authzid).
const GS2_HEADER_B64: &str = "biws";

pub(crate) struct Scram {
    password: String,
    client_nonce: String,
    client_first_bare: String,
    expected_server_signature: Option<Vec<u8>>,
}

impl Scram {
    pub(crate) fn new(username: &str, password: &str) -> Self {
        let mut bytes = [0u8; 18];
        ring::rand::SystemRandom::new()
            .fill(&mut bytes)
            .expect("the OS random number generator failed");
        Self::with_nonce(username, password, &B64.encode(bytes))
    }

    fn with_nonce(username: &str, password: &str, nonce: &str) -> Self {
        // TODO: SASLprep the username and password (matters only for non-ASCII).
        let name = username.replace('=', "=3D").replace(',', "=2C");
        Self {
            password: password.to_owned(),
            client_nonce: nonce.to_owned(),
            client_first_bare: format!("n={name},r={nonce}"),
            expected_server_signature: None,
        }
    }

    /// The first message we send.
    pub(crate) fn client_first(&self) -> String {
        format!("n,,{}", self.client_first_bare)
    }

    /// Answers the server's first message (`r=…,s=…,i=…`) with our proof.
    pub(crate) fn client_final(&mut self, server_first: &str) -> Result<String, String> {
        let attr = |key: char| {
            server_first
                .split(',')
                .find_map(|kv| kv.strip_prefix(key)?.strip_prefix('='))
        };
        if let Some(e) = attr('e') {
            return Err(format!("server error: {e}"));
        }
        let nonce = attr('r').ok_or("server sent no nonce")?;
        if !nonce.starts_with(&self.client_nonce) || nonce.len() == self.client_nonce.len() {
            return Err("server nonce doesn't extend ours".into());
        }
        let salt = B64
            .decode(attr('s').ok_or("server sent no salt")?)
            .map_err(|_| "server salt isn't valid base64")?;
        let iterations: u32 = attr('i')
            .and_then(|i| i.parse().ok())
            .ok_or("server sent no iteration count")?;
        if iterations > MAX_ITERATIONS {
            return Err(format!(
                "server asked for {iterations} iterations; refusing"
            ));
        }
        let iterations = NonZeroU32::new(iterations).ok_or("server sent zero iterations")?;

        let mut salted = [0u8; 32];
        pbkdf2::derive(
            pbkdf2::PBKDF2_HMAC_SHA256,
            iterations,
            &salt,
            self.password.as_bytes(),
            &mut salted,
        );
        let salted_key = hmac::Key::new(hmac::HMAC_SHA256, &salted);
        let client_key = hmac::sign(&salted_key, b"Client Key");
        let stored_key = digest::digest(&digest::SHA256, client_key.as_ref());

        let without_proof = format!("c={GS2_HEADER_B64},r={nonce}");
        let auth_message = format!("{},{server_first},{without_proof}", self.client_first_bare);
        let signature = hmac::sign(
            &hmac::Key::new(hmac::HMAC_SHA256, stored_key.as_ref()),
            auth_message.as_bytes(),
        );
        let proof: Vec<u8> = client_key
            .as_ref()
            .iter()
            .zip(signature.as_ref())
            .map(|(k, s)| k ^ s)
            .collect();

        let server_key = hmac::sign(&salted_key, b"Server Key");
        let server_signature = hmac::sign(
            &hmac::Key::new(hmac::HMAC_SHA256, server_key.as_ref()),
            auth_message.as_bytes(),
        );
        self.expected_server_signature = Some(server_signature.as_ref().to_vec());
        Ok(format!("{without_proof},p={}", B64.encode(proof)))
    }

    /// Whether we've sent our proof and now expect the server's signature.
    pub(crate) fn has_proof(&self) -> bool {
        self.expected_server_signature.is_some()
    }

    /// Checks the server's final message (`v=…`), proving it knows the password.
    pub(crate) fn verify_server_final(&self, server_final: &str) -> Result<(), String> {
        if let Some(e) = server_final.strip_prefix("e=") {
            return Err(format!("server error: {e}"));
        }
        let got = server_final
            .strip_prefix("v=")
            .and_then(|v| B64.decode(v).ok())
            .ok_or("server sent no signature")?;
        let expected = self
            .expected_server_signature
            .as_deref()
            .ok_or("out-of-order SCRAM message")?;
        // Constant-time comparison isn't needed here: this is the server proving itself to us.
        if got == expected {
            Ok(())
        } else {
            Err("the server's signature is wrong (it may not know your password)".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The example exchange from RFC 7677 section 3.
    #[test]
    fn rfc7677_example() {
        let mut scram = Scram::with_nonce("user", "pencil", "rOprNGfwEbeRWgbNEkqO");
        assert_eq!(scram.client_first(), "n,,n=user,r=rOprNGfwEbeRWgbNEkqO");
        let client_final = scram
            .client_final("r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=4096")
            .unwrap();
        assert_eq!(
            client_final,
            "c=biws,r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,p=dHzbZapWIk4jUhN+Ute9ytag9zjfMHgsqmmiz7AndVQ="
        );
        scram
            .verify_server_final("v=6rriTRBi23WpRR/wtup+mMhUZUn/dB5nLTJRsjl95G4=")
            .unwrap();
        assert!(scram.verify_server_final("v=AAAA").is_err());
    }

    #[test]
    fn rejects_bad_server_messages() {
        let mut s = Scram::with_nonce("u", "p", "abc");
        assert!(s.client_final("r=xyz,s=AAAA,i=4096").is_err()); // nonce not ours
        assert!(s.client_final("r=abc,s=AAAA,i=4096").is_err()); // nonce not extended
        assert!(s.client_final("r=abcd,s=AAAA,i=99999999").is_err()); // too many iterations
        assert!(s.client_final("e=invalid-proof").is_err());
        assert!(s.verify_server_final("v=AAAA").is_err()); // before client_final
    }

    #[test]
    fn escapes_username() {
        let s = Scram::with_nonce("a=b,c", "p", "n");
        assert_eq!(s.client_first(), "n,,n=a=3Db=2Cc,r=n");
    }
}
